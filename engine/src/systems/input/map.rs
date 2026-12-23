use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Formatter};
use ui::egui;

use bevy::input::InputSystems;
use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy_egui::helpers::bevy_to_egui_physical_key;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::value::{Error as NameError, StrDeserializer};
use serde::de::{DeserializeSeed, Error, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use strum::{EnumDiscriminants, IntoStaticStr, VariantArray};

use super::InputMessages;
use super::scope;
use crate::core::content::{
    Content, ContentProblem, Loading, RowCheck, SETTINGS_FILE, SchemaMark, laid_as_group, serial,
};
use crate::core::text::{
    InputRef, KeyNames, PluggedSpan, SpanDef, SpanKinds, SpanText, TextKey, TextPiece,
};
use crate::systems::GameSettings;
use crate::systems::messages::{self, messages};
use ui::keys::{CapFace, KeyCap, MouseGlyph};

#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum InputAction {
    Interact,
    Select,
    InspectItem,
    UseItem,
    DropItem,
    /// Asks how many to split off a stack of items into a stack of its own.
    SplitStack,
    PlaceItem,
    PlaceStack,
    CarryItem,
    OpenCharacter,
    OpenSkills,
    OpenQuests,
    OpenMap,
    OpenHistory,
    OpenSocial,
    OpenSettings,
    /// Accepts the request on the card in front.
    AcceptRequest,
    /// Denies the request on the card in front.
    DenyRequest,
    Dismiss,
    SubmitText,
    /// Takes the selected way to go on with what is being typed.
    CompleteText,
    /// Turns what is being read a page back, toward what came earlier.
    PageBack,
    PageForward,
    /// Shows the next of chat's tabs, round to the first from the last.
    NextChatTab,
    PreviousChatTab,
    /// Brings back the line sent before the one in the chat field.
    RecallEarlier,
    /// Brings back the line sent after the one in the chat field, or what was being typed.
    RecallLater,
    TakeDefault,
    /// Changes every option of a look being made that isn't kept.
    Randomize,
    Respawn,
    TurnLeft,
    TurnRight,
    TiltUp,
    TiltDown,
    CameraHome,
    TurnCamera,
    TiltCamera,
    /// Brings the camera closer, or a map the pointer is on.
    ZoomIn,
    ZoomOut,
    ChoosePrevious,
    ChooseNext,
    PickChoice,
    Advance,
    Choice1,
    Choice2,
    Choice3,
    Choice4,
    Choice5,
    Choice6,
    Choice7,
    Choice8,
    Choice9,
    BarSlot1,
    BarSlot2,
    BarSlot3,
    BarSlot4,
    BarSlot5,
    BarSlot6,
    BarSlot7,
    BarSlot8,
    BarSlot9,
    PinToBar,
    RaiseRank,
    LowerRank,
    InspectSkill,
    UseSlot,
    SlotOptions,
    AddToChat,
    /// Held, to keep the wheel of emotes open round the player's character.
    Emotes,
    /// Held or tapped, to name the items lying round the player's character.
    NameItems,
    FocusChat,
    /// Leaves the seat of what the player's character rides.
    StepOff,
    /// Opens what the player can do with the other player the pointer is on.
    ActorOptions,
}

impl InputAction {
    /// Where the settings bind the action.
    pub fn pointer(self) -> String {
        format!("/controls/{}", <&'static str>::from(self))
    }

    pub fn readings(self) -> &'static [ActionReading] {
        match self {
            InputAction::Advance | InputAction::PickChoice => {
                &[ActionReading::Press, ActionReading::Click]
            }
            InputAction::Select
            | InputAction::InspectItem
            | InputAction::UseItem
            | InputAction::DropItem
            | InputAction::SplitStack
            | InputAction::PlaceItem
            | InputAction::PlaceStack
            | InputAction::PinToBar
            | InputAction::RaiseRank
            | InputAction::LowerRank
            | InputAction::InspectSkill
            | InputAction::UseSlot
            | InputAction::SlotOptions
            | InputAction::AddToChat => &[ActionReading::Click],
            InputAction::CarryItem => &[ActionReading::Drag],
            InputAction::SubmitText
            | InputAction::CompleteText
            | InputAction::PageBack
            | InputAction::PageForward
            | InputAction::NextChatTab
            | InputAction::PreviousChatTab
            | InputAction::RecallEarlier
            | InputAction::RecallLater
            | InputAction::TakeDefault => &[ActionReading::Shortcut],
            InputAction::ZoomIn | InputAction::ZoomOut => {
                &[ActionReading::Press, ActionReading::Wheel]
            }
            _ => &[ActionReading::Press],
        }
    }
}

/// The ways the game reads an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionReading {
    Press,
    Click,
    Drag,
    Wheel,
    Shortcut,
}

impl ActionReading {
    /// The bindings the game reads for the gesture.
    pub fn bindings(self) -> &'static [InputBindingKind] {
        match self {
            ActionReading::Press => &[
                InputBindingKind::Key,
                InputBindingKind::AnyKey,
                InputBindingKind::Mouse,
            ],
            ActionReading::Click => &[InputBindingKind::Click],
            ActionReading::Drag => &[InputBindingKind::Drag],
            ActionReading::Wheel => &[InputBindingKind::Wheel],
            ActionReading::Shortcut => &[InputBindingKind::Key],
        }
    }
}

/// What sets off every action. The engine fixes which actions there are; a game picks what each is
/// bound to, of the kinds the action reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Controls(BTreeMap<InputAction, Vec<InputBinding>>);

impl Controls {
    pub fn bindings(&self, action: InputAction) -> &[InputBinding] {
        self.0.get(&action).map_or(&[], Vec::as_slice)
    }

    pub fn iter(&self) -> impl Iterator<Item = (InputAction, &[InputBinding])> {
        self.0
            .iter()
            .map(|(action, bindings)| (*action, bindings.as_slice()))
    }

    pub fn bind(&mut self, action: InputAction, bindings: Vec<InputBinding>) {
        self.0.insert(action, bindings);
    }
}

/// Tells of every action a whole game leaves with nothing that sets it off.
pub fn check_bound(loading: &mut Loading) {
    let content = loading.content();
    let Some(GameSettings { controls, .. }) = content.try_built::<GameSettings>() else {
        return;
    };
    for &action in InputAction::VARIANTS {
        if controls.bindings(action).is_empty() {
            let name: &str = action.into();
            loading.json_error(
                SETTINGS_FILE,
                &action.pointer(),
                ContentProblem::new(
                    "action without a key",
                    format!("nothing sets off {name}"),
                    "a key or a button of the mouse for every action",
                ),
            );
        }
    }
}

/// A key or a button of the mouse, and what is held with it, as the settings write one.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlInput {
    /// The key, by the name of its place on the keyboard (KeyE, Escape), a button of the mouse
    /// (mouse_left, mouse_right, mouse_middle, mouse_back, mouse_forward, mouse_6), a turn of the
    /// wheel (wheel_up, wheel_down), or any_key.
    #[schemars(transform = SchemaMark::Start.with("KeyE"))]
    pub input: String,
    /// How many clicks in a row it takes, of a button that is clicked.
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(
        with = "u8",
        extend("minimum" = 1, "maximum" = 3, "default" = 1),
        transform = SchemaMark::Count.with(true)
    )]
    pub times: Clicks,
    /// Only while Ctrl is held.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub ctrl: bool,
    /// Only while Shift is held.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub shift: bool,
    /// Only while Alt is held.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub alt: bool,
    /// Only while the Windows or Command key is held.
    #[schemars(extend("default" = false))]
    #[serde(default, rename = "super", skip_serializing_if = "serial::is_false")]
    pub super_key: bool,
}

/// What `action` is bound to by `written`, where the action reads such a thing: whether a button of
/// the mouse is held, clicked or dragged follows from what the action reads.
fn bound(action: InputAction, written: &ControlInput) -> Result<InputBinding, String> {
    let name: &str = action.into();
    let ControlInput {
        input,
        times,
        ctrl,
        shift,
        alt,
        super_key,
    } = written;
    let held = KeyModifiers {
        ctrl: *ctrl,
        shift: *shift,
        alt: *alt,
        super_key: *super_key,
    };
    let reads = |reading| action.readings().contains(&reading);
    let presses = reads(ActionReading::Press);
    let binding = if let Some(button) = mouse_button(input) {
        let gesture = if reads(ActionReading::Click) {
            InputBinding::Click(ClickGesture {
                button,
                times: *times,
                modifiers: KeyModifiers::NONE,
            })
        } else if reads(ActionReading::Drag) {
            InputBinding::drag(button)
        } else if presses {
            InputBinding::mouse(button)
        } else {
            return Err(format!(
                "{name} can't read a button of the mouse: it takes keys"
            ));
        };
        if pointer_button(button).is_none() && !matches!(gesture, InputBinding::Mouse { .. }) {
            return Err(format!(
                "{name} can't read {input}: it takes the left, right, middle, back or forward button"
            ));
        }
        gesture
    } else if let Some(turn) = wheel_turn(input) {
        if !reads(ActionReading::Wheel) {
            return Err(format!("{name} can't read the wheel"));
        }
        InputBinding::wheel(turn)
    } else if input == ANY_KEY {
        if !presses {
            return Err(format!("{name} can't read any key"));
        }
        if held != KeyModifiers::NONE {
            return Err("any_key takes nothing held with it".to_owned());
        }
        InputBinding::AnyKey
    } else {
        let key = KeyCode::deserialize(StrDeserializer::<NameError>::new(input))
            .map_err(|_| format!("no key named {input}"))?;
        if !presses && !reads(ActionReading::Shortcut) {
            return Err(format!(
                "{name} can't read a key: it takes a button of the mouse"
            ));
        }
        InputBinding::key(key)
    };
    if *times != Clicks::Single && !matches!(binding, InputBinding::Click(_)) {
        return Err(format!(
            "times {}, which only a button of the mouse that is clicked takes",
            u8::from(*times)
        ));
    }
    Ok(binding.with(held))
}

impl From<&InputBinding> for ControlInput {
    fn from(binding: &InputBinding) -> ControlInput {
        let KeyModifiers {
            ctrl,
            shift,
            alt,
            super_key,
        } = binding.modifiers();
        let (input, times) = match *binding {
            InputBinding::Key(gesture) => (format!("{:?}", gesture.key), Clicks::Single),
            InputBinding::AnyKey => (ANY_KEY.to_owned(), Clicks::Single),
            InputBinding::Mouse { button, .. } => (mouse_word(button), Clicks::Single),
            InputBinding::Click(gesture) => (mouse_word(gesture.button), gesture.times),
            InputBinding::Drag(gesture) => (mouse_word(gesture.button), Clicks::Single),
            InputBinding::Wheel(gesture) => {
                let turned = match gesture.turn {
                    WheelTurn::Up => WHEEL_UP,
                    WheelTurn::Down => WHEEL_DOWN,
                };
                (turned.to_owned(), Clicks::Single)
            }
        };
        ControlInput {
            input,
            times,
            ctrl,
            shift,
            alt,
            super_key,
        }
    }
}

const ANY_KEY: &str = "any_key";
const WHEEL_UP: &str = "wheel_up";
const WHEEL_DOWN: &str = "wheel_down";
const MOUSE: &str = "mouse_";

const MOUSE_WORDS: [(&str, MouseButton); 5] = [
    ("left", MouseButton::Left),
    ("right", MouseButton::Right),
    ("middle", MouseButton::Middle),
    ("back", MouseButton::Back),
    ("forward", MouseButton::Forward),
];

fn mouse_button(input: &str) -> Option<MouseButton> {
    let button = input.strip_prefix(MOUSE)?;
    MOUSE_WORDS
        .iter()
        .find(|(word, _)| *word == button)
        .map(|(_, button)| *button)
        .or_else(|| button.parse().ok().map(MouseButton::Other))
}

fn mouse_word(button: MouseButton) -> String {
    let word = MOUSE_WORDS.iter().find(|(_, known)| *known == button);
    match (word, button) {
        (Some((word, _)), _) => format!("{MOUSE}{word}"),
        (None, MouseButton::Other(number)) => format!("{MOUSE}{number}"),
        (None, _) => format!("{MOUSE}{button:?}"),
    }
}

fn wheel_turn(input: &str) -> Option<WheelTurn> {
    match input {
        WHEEL_UP => Some(WheelTurn::Up),
        WHEEL_DOWN => Some(WheelTurn::Down),
        _ => None,
    }
}

impl Serialize for Controls {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter().map(|(action, bindings)| {
            let written: Vec<ControlInput> = bindings.iter().map(ControlInput::from).collect();
            (action, written)
        }))
    }
}

impl<'de> Deserialize<'de> for Controls {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Controls, D::Error> {
        deserializer.deserialize_map(ReadControls)
    }
}

struct ReadControls;

impl<'de> Visitor<'de> for ReadControls {
    type Value = Controls;

    fn expecting(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("a list of keys and buttons for each action")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Controls, A::Error> {
        let mut controls = Controls::default();
        // An error is told at the keys it passed only where each was read as text.
        while let Some(name) = map.next_key::<String>()? {
            let action = InputAction::deserialize(name.into_deserializer())?;
            controls.bind(action, map.next_value_seed(ReadBindings(action))?);
        }
        Ok(controls)
    }
}

struct ReadBindings(InputAction);

impl<'de> DeserializeSeed<'de> for ReadBindings {
    type Value = Vec<InputBinding>;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Self::Value, D::Error> {
        from.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for ReadBindings {
    type Value = Vec<InputBinding>;

    fn expecting(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("a list of keys and buttons")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut bindings = Vec::new();
        while let Some(binding) = seq.next_element_seed(ReadBinding(self.0))? {
            bindings.push(binding);
        }
        Ok(bindings)
    }
}

struct ReadBinding(InputAction);

impl<'de> DeserializeSeed<'de> for ReadBinding {
    type Value = InputBinding;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<InputBinding, D::Error> {
        bound(self.0, &ControlInput::deserialize(from)?).map_err(D::Error::custom)
    }
}

/// Every action keys a row of its own: a sheet lists them, and none is added, removed or renamed.
impl JsonSchema for Controls {
    fn schema_name() -> Cow<'static, str> {
        "Controls".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let actions = generator.subschema_for::<InputAction>();
        let inputs = generator.subschema_for::<Vec<ControlInput>>();
        let mut schema = json_schema!({
            "type": "object",
            "propertyNames": actions,
            "additionalProperties": inputs,
        });
        laid_as_group(&mut schema);
        schema
    }
}

/// Declares the message that names each action, and which of them names which.
macro_rules! action_messages {
    ($($(#[$meta:meta])* $message:ident: $action:ident,)+) => {
        messages! {
            /// What players read each action as, where its keys are shown and bound.
            pub struct ActionMessages {
                $($(#[$meta])* $message,)+
            }
        }

        impl ActionMessages {
            /// What players read `action` as.
            pub fn of(&self, action: InputAction) -> &str {
                match action {
                    $(InputAction::$action => self.$message(),)+
                }
            }
        }
    };
}

action_messages! {
    /// Walks where the player clicks, or attacks, talks to or picks up what is there.
    interact: Interact,
    /// Selects a row or ticks a box.
    select: Select,
    /// Shows an item's card.
    inspect_item: InspectItem,
    /// Uses an item, wears it or takes it off.
    use_item: UseItem,
    /// Drops an item from the inventory.
    drop_item: DropItem,
    /// Splits a stack in two, or moves some of it to or from an open window.
    split_stack: SplitStack,
    /// Moves one of an item to or from an open window.
    place_item: PlaceItem,
    /// Moves a whole stack to or from an open window.
    place_stack: PlaceStack,
    /// Carries an item or a skill to where it goes.
    carry_item: CarryItem,
    /// Opens the tab with the character.
    open_character: OpenCharacter,
    /// Opens the tab with the skills.
    open_skills: OpenSkills,
    /// Opens the tab with the quests.
    open_quests: OpenQuests,
    /// Opens the tab with the map.
    open_map: OpenMap,
    /// Opens the tab with what happened lately.
    open_history: OpenHistory,
    /// Opens the tab with friends and the party.
    open_social: OpenSocial,
    /// Opens the tab with the settings.
    open_settings: OpenSettings,
    /// Accepts the request on the card in front.
    accept_request: AcceptRequest,
    /// Denies the request on the card in front.
    deny_request: DenyRequest,
    /// Steps out of what is open, or opens the menu.
    dismiss: Dismiss,
    /// Sends what the player typed.
    submit_text: SubmitText,
    /// Takes the suggested way to go on typing.
    complete_text: CompleteText,
    /// Reads a page back through what was said.
    page_back: PageBack,
    /// Reads a page on toward the latest line.
    page_forward: PageForward,
    /// Shows the next of chat's tabs.
    next_chat_tab: NextChatTab,
    /// Shows the tab of chat before this one.
    previous_chat_tab: PreviousChatTab,
    /// Brings back an earlier line of the player's own.
    recall_earlier: RecallEarlier,
    /// Brings back a later line of the player's own.
    recall_later: RecallLater,
    /// Gives a question its default answer.
    take_default: TakeDefault,
    /// Changes what isn't kept of a look being made.
    randomize: Randomize,
    /// Gets the character up after it fell.
    respawn: Respawn,
    /// Turns the camera left.
    turn_left: TurnLeft,
    /// Turns the camera right.
    turn_right: TurnRight,
    /// Tilts the camera up toward the horizon.
    tilt_up: TiltUp,
    /// Tilts the camera down.
    tilt_down: TiltDown,
    /// Brings the camera back to where it began.
    camera_home: CameraHome,
    /// Turns the camera while held, as the pointer moves.
    turn_camera: TurnCamera,
    /// Tilts the camera while held, as the pointer moves.
    tilt_camera: TiltCamera,
    /// Brings the camera closer, or the map under the pointer.
    zoom_in: ZoomIn,
    /// Draws the camera back, or widens the map under the pointer.
    zoom_out: ZoomOut,
    /// Moves to the choice before.
    choose_previous: ChoosePrevious,
    /// Moves to the choice after.
    choose_next: ChooseNext,
    /// Picks the selected choice, or the one clicked.
    pick_choice: PickChoice,
    /// Finishes a line, or goes on to the next.
    advance: Advance,
    /// Picks the first choice.
    choice1: Choice1,
    /// Picks the second choice.
    choice2: Choice2,
    /// Picks the third choice.
    choice3: Choice3,
    /// Picks the fourth choice.
    choice4: Choice4,
    /// Picks the fifth choice.
    choice5: Choice5,
    /// Picks the sixth choice.
    choice6: Choice6,
    /// Picks the seventh choice.
    choice7: Choice7,
    /// Picks the eighth choice.
    choice8: Choice8,
    /// Picks the ninth choice.
    choice9: Choice9,
    /// Uses what the first slot of the bar holds.
    bar_slot1: BarSlot1,
    /// Uses what the second slot of the bar holds.
    bar_slot2: BarSlot2,
    /// Uses what the third slot of the bar holds.
    bar_slot3: BarSlot3,
    /// Uses what the fourth slot of the bar holds.
    bar_slot4: BarSlot4,
    /// Uses what the fifth slot of the bar holds.
    bar_slot5: BarSlot5,
    /// Uses what the sixth slot of the bar holds.
    bar_slot6: BarSlot6,
    /// Uses what the seventh slot of the bar holds.
    bar_slot7: BarSlot7,
    /// Uses what the eighth slot of the bar holds.
    bar_slot8: BarSlot8,
    /// Uses what the ninth slot of the bar holds.
    bar_slot9: BarSlot9,
    /// Puts something on the bar, or takes it off.
    pin_to_bar: PinToBar,
    /// Picks one more rank of a skill in the tree.
    raise_rank: RaiseRank,
    /// Takes back a rank picked in the tree.
    lower_rank: LowerRank,
    /// Shows a skill's card.
    inspect_skill: InspectSkill,
    /// Uses what a slot of the bar holds.
    use_slot: UseSlot,
    /// Opens the options of a slot of the bar.
    slot_options: SlotOptions,
    /// Adds what the pointer is on to the chat message.
    add_to_chat: AddToChat,
    /// Holds the wheel of emotes open.
    emotes: Emotes,
    /// Names the items lying nearby.
    name_items: NameItems,
    /// Starts typing in chat.
    focus_chat: FocusChat,
    /// Steps off what the character rides.
    step_off: StepOff,
    /// Shows what can be done with another player's character.
    actor_options: ActorOptions,
}

impl ActionMessages {
    /// Refuses a name too long for the rows that show it.
    pub fn check_length(&self, cx: &mut RowCheck) {
        for &action in InputAction::VARIANTS {
            cx.text(action.pointer(), self.of(action), 1, 80);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, EnumDiscriminants)]
#[serde(tag = "type", rename_all = "snake_case")]
#[strum_discriminants(
    name(InputBindingKind),
    derive(IntoStaticStr),
    strum(serialize_all = "snake_case")
)]
pub enum InputBinding {
    /// A key pressed.
    Key(KeyGesture),
    /// Whichever key is pressed.
    AnyKey,
    /// A button of the mouse pressed, wherever the pointer is.
    Mouse {
        /// The button of the mouse that is pressed.
        button: MouseButton,
        #[serde(flatten)]
        modifiers: KeyModifiers,
    },
    /// A click on what the action is about.
    Click(ClickGesture),
    /// A drag begun on what the action is about.
    Drag(DragGesture),
    /// A turn of the wheel.
    Wheel(WheelGesture),
}

impl InputBinding {
    /// Whether this binding answers wherever `other` would, before `other` can: the same
    /// gesture, or a press or a shorter run of clicks of the same button with the same modifiers,
    /// which fires on the first click of `other`'s run.
    pub fn preempts(&self, other: &InputBinding) -> bool {
        match (self, other) {
            (InputBinding::Click(first), InputBinding::Click(run)) => {
                first.button == run.button
                    && first.modifiers == run.modifiers
                    && first.times <= run.times
            }
            (InputBinding::Mouse { button, modifiers }, InputBinding::Click(run)) => {
                *button == run.button && *modifiers == run.modifiers
            }
            _ => self == other,
        }
    }

    pub const fn key(key: KeyCode) -> InputBinding {
        InputBinding::Key(KeyGesture {
            key,
            modifiers: KeyModifiers::NONE,
        })
    }

    pub const fn mouse(button: MouseButton) -> InputBinding {
        InputBinding::Mouse {
            button,
            modifiers: KeyModifiers::NONE,
        }
    }

    pub const fn click(button: MouseButton) -> InputBinding {
        InputBinding::Click(ClickGesture {
            button,
            times: Clicks::Single,
            modifiers: KeyModifiers::NONE,
        })
    }

    pub const fn drag(button: MouseButton) -> InputBinding {
        InputBinding::Drag(DragGesture {
            button,
            modifiers: KeyModifiers::NONE,
        })
    }

    pub const fn wheel(turn: WheelTurn) -> InputBinding {
        InputBinding::Wheel(WheelGesture {
            turn,
            modifiers: KeyModifiers::NONE,
        })
    }

    pub const fn with(self, held: KeyModifiers) -> InputBinding {
        match self {
            InputBinding::Key(gesture) => InputBinding::Key(KeyGesture {
                modifiers: gesture.modifiers.and(held),
                ..gesture
            }),
            InputBinding::AnyKey => InputBinding::AnyKey,
            InputBinding::Mouse { button, modifiers } => InputBinding::Mouse {
                button,
                modifiers: modifiers.and(held),
            },
            InputBinding::Click(gesture) => InputBinding::Click(ClickGesture {
                modifiers: gesture.modifiers.and(held),
                ..gesture
            }),
            InputBinding::Drag(gesture) => InputBinding::Drag(DragGesture {
                modifiers: gesture.modifiers.and(held),
                ..gesture
            }),
            InputBinding::Wheel(gesture) => InputBinding::Wheel(WheelGesture {
                modifiers: gesture.modifiers.and(held),
                ..gesture
            }),
        }
    }

    fn modifiers(self) -> KeyModifiers {
        match self {
            InputBinding::Key(gesture) => gesture.modifiers,
            InputBinding::AnyKey => KeyModifiers::NONE,
            InputBinding::Mouse { modifiers, .. } => modifiers,
            InputBinding::Click(gesture) => gesture.modifiers,
            InputBinding::Drag(gesture) => gesture.modifiers,
            InputBinding::Wheel(gesture) => gesture.modifiers,
        }
    }

    /// The gesture alone, with nothing held beside it.
    fn bare(self) -> InputBinding {
        match self {
            InputBinding::Key(gesture) => InputBinding::key(gesture.key),
            InputBinding::AnyKey => InputBinding::AnyKey,
            InputBinding::Mouse { button, .. } => InputBinding::mouse(button),
            InputBinding::Click(gesture) => InputBinding::Click(ClickGesture {
                modifiers: KeyModifiers::NONE,
                ..gesture
            }),
            InputBinding::Drag(gesture) => InputBinding::drag(gesture.button),
            InputBinding::Wheel(gesture) => InputBinding::wheel(gesture.turn),
        }
    }

    /// What a player reads for the binding: its name, and the key cap or mouse glyph it is drawn as.
    pub fn cap(&self, words: &InputMessages) -> KeyCap {
        let modifiers = self.modifiers();
        let (face, name) = match *self {
            InputBinding::Key(gesture) => {
                let name = key_name(words, gesture.key);
                (CapFace::Text(name.clone()), name)
            }
            InputBinding::AnyKey => (
                CapFace::Text(words.any_key().to_owned()),
                words.any_key().to_owned(),
            ),
            InputBinding::Mouse { button, .. } => mouse_cap(words, button, Clicks::Single, false),
            InputBinding::Click(gesture) => mouse_cap(words, gesture.button, gesture.times, false),
            InputBinding::Drag(gesture) => mouse_cap(words, gesture.button, Clicks::Single, true),
            InputBinding::Wheel(gesture) => {
                let (glyph, name) = match gesture.turn {
                    WheelTurn::Up => (MouseGlyph::WheelUp, words.wheel_up()),
                    WheelTurn::Down => (MouseGlyph::WheelDown, words.wheel_down()),
                };
                let face = CapFace::Mouse {
                    glyph,
                    presses: 1,
                    drag: false,
                };
                (face, name.to_owned())
            }
        };
        let held = held_names(words, modifiers);
        let name = held
            .iter()
            .map(|held| format!("{held}+"))
            .chain([name])
            .collect();
        KeyCap { held, face, name }
    }

    pub fn name(&self, words: &InputMessages) -> String {
        self.cap(words).name
    }
}

#[derive(Resource, Clone, Debug, PartialEq)]
pub struct InputMap {
    words: InputMessages,
    bindings: HashMap<InputAction, Vec<InputBinding>>,
    own_keys: KeyModifiers,
    /// Every modifier the game binds a gesture with, by the gesture alone.
    bound_with: HashMap<InputBinding, KeyModifiers>,
}

impl InputMap {
    pub fn new(content: &Content) -> InputMap {
        let bindings: HashMap<InputAction, Vec<InputBinding>> = content
            .built::<GameSettings>()
            .controls
            .iter()
            .map(|(action, bindings)| (action, bindings.to_vec()))
            .collect();
        let own_keys = bindings
            .values()
            .flatten()
            .filter_map(|binding| match binding {
                InputBinding::Key(gesture) => Some(KeyModifiers::of(gesture.key)),
                _ => None,
            })
            .fold(KeyModifiers::NONE, KeyModifiers::and);
        let mut bound_with: HashMap<InputBinding, KeyModifiers> = HashMap::new();
        for binding in bindings.values().flatten() {
            let with = bound_with.entry(binding.bare()).or_default();
            *with = with.and(binding.modifiers());
        }
        InputMap {
            words: messages::of(content).input.clone(),
            bindings,
            own_keys,
            bound_with,
        }
    }

    pub fn words(&self) -> &InputMessages {
        &self.words
    }

    pub fn bindings(&self, action: InputAction) -> &[InputBinding] {
        self.bindings.get(&action).map_or(&[], Vec::as_slice)
    }

    /// Whether a binding of one of `first`, read before `action` where both are, answers before a
    /// binding of `action` can.
    pub fn preempted(&self, first: &[InputAction], action: InputAction) -> bool {
        first.iter().any(|&before| {
            self.bindings(before).iter().any(|binding| {
                self.bindings(action)
                    .iter()
                    .any(|other| binding.preempts(other))
            })
        })
    }

    /// Whether the modifiers held are just those `gesture` asks for. A modifier the game binds
    /// as an action's own key is that key: held, it stands in no gesture's way, except where the
    /// game also binds the gesture with it, and then it means that binding.
    fn holds(&self, keys: &ButtonInput<KeyCode>, gesture: InputBinding) -> bool {
        let wanted = gesture.modifiers();
        let meant = self
            .bound_with
            .get(&gesture.bare())
            .map_or(wanted, |with| with.and(wanted));
        KeyModifiers::held(keys).without(self.own_keys.without(meant)) == wanted
    }

    pub fn cap(&self, action: InputAction) -> Option<KeyCap> {
        self.bindings(action)
            .first()
            .map(|binding| binding.cap(&self.words))
    }

    pub fn shortcut(&self, action: InputAction) -> Option<egui::KeyboardShortcut> {
        self.bindings(action)
            .iter()
            .find_map(|binding| match binding {
                InputBinding::Key(gesture) => Some(egui::KeyboardShortcut::new(
                    gesture.modifiers.egui(),
                    bevy_to_egui_physical_key(&gesture.key)?,
                )),
                _ => None,
            })
    }

    /// The cap every action is bound to, as lines name their keys.
    pub fn key_names(&self) -> KeyNames {
        KeyNames(
            InputAction::VARIANTS
                .iter()
                .filter_map(|&action| Some((action.into(), self.cap(action)?)))
                .collect(),
        )
    }
}

/// Whether `action` was pressed this frame, in a place that reads it.
pub fn just_pressed(world: &World, action: InputAction) -> bool {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let mouse = world.resource::<ButtonInput<MouseButton>>();
    let map = world.resource::<InputMap>();
    scope::reads(world, action)
        && map.bindings(action).iter().any(|binding| match *binding {
            InputBinding::Key(gesture) => gesture.just_pressed(keys, map),
            InputBinding::AnyKey => keys.get_just_pressed().next().is_some(),
            InputBinding::Mouse { button, .. } => {
                mouse.just_pressed(button) && map.holds(keys, *binding)
            }
            InputBinding::Click(_) | InputBinding::Drag(_) | InputBinding::Wheel(_) => false,
        })
}

pub fn just_pressed_index(world: &World, actions: &[InputAction]) -> Option<usize> {
    actions
        .iter()
        .position(|action| just_pressed(world, *action))
}

pub fn pressed(world: &World, action: InputAction) -> bool {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let mouse = world.resource::<ButtonInput<MouseButton>>();
    let map = world.resource::<InputMap>();
    scope::reads(world, action)
        && map.bindings(action).iter().any(|binding| match *binding {
            InputBinding::Key(gesture) => gesture.pressed(keys, map),
            InputBinding::AnyKey => keys.get_pressed().next().is_some(),
            InputBinding::Mouse { button, .. } => {
                mouse.pressed(button) && map.holds(keys, *binding)
            }
            InputBinding::Click(_) | InputBinding::Drag(_) | InputBinding::Wheel(_) => false,
        })
}

pub fn clicked(world: &World, action: InputAction, response: &egui::Response) -> bool {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let map = world.resource::<InputMap>();
    map.bindings(action).iter().any(|binding| match binding {
        InputBinding::Click(gesture) => gesture.clicked(response, keys, map),
        _ => false,
    })
}

pub fn drag_started(world: &World, action: InputAction, response: &egui::Response) -> bool {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let map = world.resource::<InputMap>();
    map.bindings(action).iter().any(|binding| match binding {
        InputBinding::Drag(gesture) => gesture.started(response, keys, map),
        _ => false,
    })
}

/// How many notches the wheel turned for `action` this frame. Like a click, a turn belongs to
/// whatever the pointer is on, so whoever asks has it.
pub fn wheeled(world: &World, action: InputAction) -> u32 {
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let turned = world
        .get_resource::<WheelNotches>()
        .map_or(0, |notches| notches.turned);
    let map = world.resource::<InputMap>();
    map.bindings(action)
        .iter()
        .filter_map(|binding| match binding {
            InputBinding::Wheel(gesture) => Some(gesture.notches(turned, keys, map)),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// Whether a turn of the wheel is one of the ways `action` is bound.
pub fn takes_wheel(world: &World, action: InputAction) -> bool {
    world
        .resource::<InputMap>()
        .bindings(action)
        .iter()
        .any(|binding| matches!(binding, InputBinding::Wheel(_)))
}

pub fn input(action: InputAction) -> TextPiece {
    TextPiece::Key(TextKey::Input(action.into()))
}

/// Registers the kinds of span this system draws.
pub fn spans(kinds: &mut SpanKinds) {
    kinds.add::<ActionCap>("action_cap");
    kinds.add::<BindingCap>("binding_cap");
}

/// A key or button as a cap in a line, showing how the action is bound now.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ActionCap(pub InputAction);

/// A key or button as a cap in a line, bound to no action of the game's own.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct BindingCap(pub InputBinding);

impl SpanDef for ActionCap {
    fn pieces(&self, _: &Content) -> Vec<TextPiece> {
        vec![input(self.0)]
    }

    fn words(&self, _: &Content, keys: Option<&KeyNames>) -> String {
        keys.and_then(|keys| keys.0.get(&InputRef::from(self.0)))
            .map(|cap| cap.name.clone())
            .unwrap_or_default()
    }

    fn word_count(&self, _: &Content) -> usize {
        1
    }
}

impl SpanDef for BindingCap {
    fn pieces(&self, content: &Content) -> Vec<TextPiece> {
        let cap = self.0.cap(&messages::of(content).input);
        vec![TextPiece::Key(TextKey::Cap(cap))]
    }

    fn words(&self, content: &Content, keys: Option<&KeyNames>) -> String {
        keys.map(|_| self.0.cap(&messages::of(content).input).name)
            .unwrap_or_default()
    }

    fn word_count(&self, _: &Content) -> usize {
        1
    }
}

impl From<InputAction> for SpanText {
    fn from(action: InputAction) -> SpanText {
        SpanText::Part(PluggedSpan::new(ActionCap(action)))
    }
}

impl From<InputBinding> for SpanText {
    fn from(binding: InputBinding) -> SpanText {
        SpanText::Part(PluggedSpan::new(BindingCap(binding)))
    }
}

/// A line of hints, each an input followed by what it does, with a dot between one and the next.
pub fn hints<S: AsRef<str>>(hints: impl IntoIterator<Item = (InputAction, S)>) -> Vec<TextPiece> {
    hints
        .into_iter()
        .enumerate()
        .flat_map(|(index, (action, does))| {
            let separator = (index > 0).then(|| TextPiece::text(" · "));
            separator.into_iter().chain([
                input(action),
                TextPiece::text(format!(" {}", does.as_ref())),
            ])
        })
        .collect()
}

impl From<InputAction> for InputRef {
    fn from(action: InputAction) -> InputRef {
        InputRef(action as u16)
    }
}

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<WheelNotches>().add_systems(
        PreUpdate,
        (
            publish.run_if(resource_exists_and_changed::<InputMap>),
            count_notches.after(InputSystems),
        ),
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyGesture {
    /// The key that is pressed.
    pub key: KeyCode,
    #[serde(flatten)]
    pub modifiers: KeyModifiers,
}

impl KeyGesture {
    pub fn just_pressed(&self, keys: &ButtonInput<KeyCode>, map: &InputMap) -> bool {
        keys.just_pressed(self.key) && map.holds(keys, InputBinding::Key(*self))
    }

    pub fn pressed(&self, keys: &ButtonInput<KeyCode>, map: &InputMap) -> bool {
        keys.pressed(self.key) && map.holds(keys, InputBinding::Key(*self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ClickGesture {
    /// The button of the mouse that is clicked.
    pub button: MouseButton,
    /// How many clicks in a row it takes.
    pub times: Clicks,
    #[serde(flatten)]
    pub modifiers: KeyModifiers,
}

/// How many clicks in a row make a gesture, as many as a pointer tells apart.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Default, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(try_from = "u8", into = "u8")]
pub enum Clicks {
    #[default]
    Single,
    Double,
    Triple,
}

impl TryFrom<u8> for Clicks {
    type Error = String;

    fn try_from(times: u8) -> Result<Clicks, String> {
        match times {
            1 => Ok(Clicks::Single),
            2 => Ok(Clicks::Double),
            3 => Ok(Clicks::Triple),
            _ => Err(format!("{times} clicks, not 1 to 3")),
        }
    }
}

impl From<Clicks> for u8 {
    fn from(times: Clicks) -> u8 {
        match times {
            Clicks::Single => 1,
            Clicks::Double => 2,
            Clicks::Triple => 3,
        }
    }
}

impl ClickGesture {
    fn clicked(
        &self,
        response: &egui::Response,
        keys: &ButtonInput<KeyCode>,
        map: &InputMap,
    ) -> bool {
        let Some(button) = pointer_button(self.button) else {
            return false;
        };
        let clicked = match self.times {
            Clicks::Single => response.clicked_by(button),
            Clicks::Double => response.double_clicked_by(button),
            Clicks::Triple => response.triple_clicked_by(button),
        };
        clicked && map.holds(keys, InputBinding::Click(*self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DragGesture {
    /// The button of the mouse held as it is dragged.
    pub button: MouseButton,
    #[serde(flatten)]
    pub modifiers: KeyModifiers,
}

impl DragGesture {
    fn started(
        &self,
        response: &egui::Response,
        keys: &ButtonInput<KeyCode>,
        map: &InputMap,
    ) -> bool {
        pointer_button(self.button).is_some_and(|button| response.drag_started_by(button))
            && map.holds(keys, InputBinding::Drag(*self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WheelGesture {
    pub turn: WheelTurn,
    #[serde(flatten)]
    pub modifiers: KeyModifiers,
}

/// Which way the wheel turns: up is away from the player's hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WheelTurn {
    Up,
    Down,
}

impl WheelGesture {
    fn notches(&self, turned: i32, keys: &ButtonInput<KeyCode>, map: &InputMap) -> u32 {
        if !map.holds(keys, InputBinding::Wheel(*self)) {
            return 0;
        }
        match self.turn {
            WheelTurn::Up => turned.max(0).unsigned_abs(),
            WheelTurn::Down => turned.min(0).unsigned_abs(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct KeyModifiers {
    /// Only while Ctrl is held.
    #[serde(skip_serializing_if = "serial::is_false")]
    pub ctrl: bool,
    /// Only while Shift is held.
    #[serde(skip_serializing_if = "serial::is_false")]
    pub shift: bool,
    /// Only while Alt is held.
    #[serde(skip_serializing_if = "serial::is_false")]
    pub alt: bool,
    /// Only while the Windows or Command key is held.
    #[serde(skip_serializing_if = "serial::is_false")]
    pub super_key: bool,
}

impl KeyModifiers {
    pub const NONE: KeyModifiers = KeyModifiers {
        ctrl: false,
        shift: false,
        alt: false,
        super_key: false,
    };

    pub const fn and(self, other: KeyModifiers) -> KeyModifiers {
        KeyModifiers {
            ctrl: self.ctrl || other.ctrl,
            shift: self.shift || other.shift,
            alt: self.alt || other.alt,
            super_key: self.super_key || other.super_key,
        }
    }

    const fn without(self, other: KeyModifiers) -> KeyModifiers {
        KeyModifiers {
            ctrl: self.ctrl && !other.ctrl,
            shift: self.shift && !other.shift,
            alt: self.alt && !other.alt,
            super_key: self.super_key && !other.super_key,
        }
    }

    /// The modifier `key` is, when it is one.
    fn of(key: KeyCode) -> KeyModifiers {
        KeyModifiers {
            ctrl: CTRL.contains(&key),
            shift: SHIFT.contains(&key),
            alt: ALT.contains(&key),
            super_key: SUPER.contains(&key),
        }
    }

    pub fn held(keys: &ButtonInput<KeyCode>) -> KeyModifiers {
        KeyModifiers {
            ctrl: keys.any_pressed(CTRL),
            shift: keys.any_pressed(SHIFT),
            alt: keys.any_pressed(ALT),
            super_key: keys.any_pressed(SUPER),
        }
    }

    pub fn is_modifier(key: KeyCode) -> bool {
        KeyModifiers::of(key) != KeyModifiers::NONE
    }

    fn egui(self) -> egui::Modifiers {
        egui::Modifiers {
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            mac_cmd: self.super_key,
            command: self.ctrl,
        }
    }
}

fn publish(map: Res<InputMap>, mut names: ResMut<KeyNames>) {
    *names = map.key_names();
}

/// The whole notches the wheel turned this frame, up counted above zero, and what a wheel that
/// scrolls smoothly has turned toward its next.
#[derive(Resource, Default)]
struct WheelNotches {
    turned: i32,
    toward_next: f32,
}

const PIXELS_PER_NOTCH: f32 = 60.0;

fn count_notches(scroll: Res<AccumulatedMouseScroll>, mut notches: ResMut<WheelNotches>) {
    let turned = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y,
        MouseScrollUnit::Pixel => scroll.delta.y / PIXELS_PER_NOTCH,
    };
    let gathered = notches.toward_next + turned;
    notches.turned = gathered.trunc() as i32;
    notches.toward_next = gathered.fract();
}

const CTRL: [KeyCode; 2] = [KeyCode::ControlLeft, KeyCode::ControlRight];
const SHIFT: [KeyCode; 2] = [KeyCode::ShiftLeft, KeyCode::ShiftRight];
const ALT: [KeyCode; 2] = [KeyCode::AltLeft, KeyCode::AltRight];
const SUPER: [KeyCode; 2] = [KeyCode::SuperLeft, KeyCode::SuperRight];

fn pointer_button(button: MouseButton) -> Option<egui::PointerButton> {
    match button {
        MouseButton::Left => Some(egui::PointerButton::Primary),
        MouseButton::Right => Some(egui::PointerButton::Secondary),
        MouseButton::Middle => Some(egui::PointerButton::Middle),
        MouseButton::Back => Some(egui::PointerButton::Extra1),
        MouseButton::Forward => Some(egui::PointerButton::Extra2),
        MouseButton::Other(_) => None,
    }
}

fn held_names(words: &InputMessages, modifiers: KeyModifiers) -> Vec<String> {
    [
        (modifiers.ctrl, words.ctrl()),
        (modifiers.alt, words.alt()),
        (modifiers.shift, words.shift()),
        (modifiers.super_key, words.super_key()),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .map(|(_, name)| name.to_owned())
    .collect()
}

fn key_name(words: &InputMessages, key: KeyCode) -> String {
    let named = match key {
        KeyCode::Escape => words.escape(),
        KeyCode::Space => words.space(),
        KeyCode::Enter => words.enter(),
        KeyCode::Tab => words.tab(),
        KeyCode::Backspace => words.backspace(),
        KeyCode::Delete => words.delete(),
        KeyCode::Insert => words.insert(),
        KeyCode::Home => words.home(),
        KeyCode::End => words.end(),
        KeyCode::PageUp => words.page_up(),
        KeyCode::PageDown => words.page_down(),
        KeyCode::CapsLock => words.caps_lock(),
        KeyCode::ArrowUp => return "↑".to_owned(),
        KeyCode::ArrowDown => return "↓".to_owned(),
        KeyCode::ArrowLeft => return "←".to_owned(),
        KeyCode::ArrowRight => return "→".to_owned(),
        _ if CTRL.contains(&key) => words.ctrl(),
        _ if SHIFT.contains(&key) => words.shift(),
        _ if ALT.contains(&key) => words.alt(),
        _ if SUPER.contains(&key) => words.super_key(),
        _ => {
            let debug = format!("{key:?}");
            return ["Key", "Digit"]
                .iter()
                .find_map(|prefix| debug.strip_prefix(prefix))
                .unwrap_or(&debug)
                .to_owned();
        }
    };
    named.to_owned()
}

fn mouse_cap(
    words: &InputMessages,
    button: MouseButton,
    times: Clicks,
    drag: bool,
) -> (CapFace, String) {
    let presses = u8::from(times);
    let glyph = |glyph| CapFace::Mouse {
        glyph,
        presses,
        drag,
    };
    let gesture = match (drag, times) {
        (true, _) => "drag",
        (false, Clicks::Single) => "click",
        (false, Clicks::Double) => "double_click",
        (false, Clicks::Triple) => "triple_click",
    };
    let (shown, name) = match button {
        MouseButton::Left => (Some(MouseGlyph::Left), words.left(gesture)),
        MouseButton::Right => (Some(MouseGlyph::Right), words.right(gesture)),
        MouseButton::Middle => (Some(MouseGlyph::Middle), words.middle(gesture)),
        MouseButton::Back => (Some(MouseGlyph::Back), words.back(gesture)),
        MouseButton::Forward => (Some(MouseGlyph::Forward), words.forward(gesture)),
        MouseButton::Other(number) => (None, words.other(gesture, number)),
    };
    match shown {
        Some(shown) => (glyph(shown), name),
        None => (CapFace::Text(name.clone()), name),
    }
}

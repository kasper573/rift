use strum::VariantArray;
use ui::egui::os::OperatingSystem;
use ui::egui::{InputState, Key, KeyboardShortcut, ModifierNames, Modifiers};
use ui::keys::KeyCap;

/// Every input the editor answers to. Handlers ask a key whether it was pressed or is held, and
/// every hint, menu and the key sheet names it, so a key is bound in one place only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum EditorKey {
    Search,
    Undo,
    Back,
    Forward,
    Redo,
    CloseTab,
    NextTab,
    KeySheet,
    WalkRegions,
    Larger,
    Smaller,
    PlayFromStart,
    PlayHere,
    StopPlay,
    TryIt,
    Rename,
    New,
    AddPart,
    Duplicate,
    Delete,
    Confirm,
    NewLine,
    OpenInNewTab,
    Cancel,
    Move,
    Pick,
    PutInSlot,
    Copy,
    Paste,
    SelectAll,
    ToggleSelection,
    ExtendSelection,
    MoveUnmarked,
    MarkOne,
    FineStep,
    Snapping,
    Fly,
    FlyUp,
    FlyDown,
    MoveFaster,
    MoveCamera,
    Orbit,
    Pan,
    Zoom,
    TurnScrolled,
    ContextMenu,
    ListUnderPointer,
    ArmUnderPointer,
    SearchCatalogue,
    StoreyUp,
    StoreyDown,
    SelectTool,
    MoveTool,
    TurnTool,
    ScaleTool,
    TurnClockwise,
    TurnCounter,
    SmallerBrush,
    LargerBrush,
    Smooth,
    Less,
    More,
    NextHandle,
    FrameSelection,
    PlayDay,
    Group,
    Ungroup,
    Hide,
    Reorder,
    Cut,
    StepBack,
    StepOn,
    GripMove,
    GripTurn,
    AxisX,
    AxisY,
    AxisZ,
    PlayPreview,
    NextCell,
    AddAnswer,
    AnswerFields,
    NextMessage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum KeyScope {
    Everywhere,
    Views,
    Area,
    Body,
    Spreadsheet,
    Talk,
    Text,
}

impl KeyScope {
    pub fn title(self) -> &'static str {
        match self {
            KeyScope::Everywhere => "Everywhere",
            KeyScope::Views => "3D views",
            KeyScope::Area => "Area",
            KeyScope::Body => "Body",
            KeyScope::Spreadsheet => "Spreadsheet",
            KeyScope::Talk => "Talk",
            KeyScope::Text => "Text",
        }
    }

    pub fn keys(self) -> impl Iterator<Item = EditorKey> {
        EditorKey::VARIANTS
            .iter()
            .copied()
            .filter(move |key| key.scope() == self)
    }
}

impl EditorKey {
    /// Whether the key went down this frame, unless a chord on the same key with more modifiers
    /// held claims it, so Ctrl Shift Z never also counts as Ctrl Z.
    pub fn pressed(self, input: &InputState) -> bool {
        match self.binding() {
            Binding::Press(chords) => chords.iter().any(|chord| claims(chord, input)),
            Binding::Arrows(modifiers) => arrow(input, modifiers, &ARROWS).is_some(),
            Binding::Rows(modifiers) => arrow(input, modifiers, &ROW_ARROWS).is_some(),
            Binding::Digits(modifiers) => digit(input, modifiers).is_some(),
            Binding::Hold(_) | Binding::HoldKey(_) | Binding::HoldKeys(_) => false,
        }
    }

    /// Like `pressed`, and takes the key from the frame's input so nothing else answers it.
    pub(crate) fn consume(self, input: &mut InputState) -> bool {
        let Binding::Press(chords) = self.binding() else {
            return self.pressed(input);
        };
        let pressed = chords.iter().any(|chord| claims(chord, input));
        if pressed {
            for chord in &chords {
                input.consume_shortcut(chord);
            }
        }
        pressed
    }

    pub fn held(self, input: &InputState) -> bool {
        match self.binding() {
            Binding::HoldKey(key) => input.key_down(key),
            _ => self.held_among(input.modifiers),
        }
    }

    /// Whether a modifier key is among `modifiers`, as recorded with a click.
    pub(crate) fn held_among(self, modifiers: Modifiers) -> bool {
        match self.binding() {
            Binding::Hold(held) => modifiers.contains(held),
            _ => false,
        }
    }

    pub(crate) fn is_down(self, input: &InputState) -> bool {
        match self.binding() {
            Binding::Press(chords) => chords.iter().any(|chord| input.key_down(chord.logical_key)),
            _ => self.held(input),
        }
    }

    /// The step an arrow key pressed this frame takes, one metre or cell along its axis.
    pub fn arrow(self, input: &InputState) -> Option<[i32; 2]> {
        match self.binding() {
            Binding::Arrows(modifiers) => arrow(input, modifiers, &ARROWS),
            Binding::Rows(modifiers) => arrow(input, modifiers, &ROW_ARROWS),
            _ => None,
        }
    }

    /// Like `arrow`, and takes the arrow key from the frame's input so nothing else answers it.
    pub(crate) fn take_arrow(self, input: &mut InputState) -> Option<[i32; 2]> {
        let (modifiers, arrows) = match self.binding() {
            Binding::Arrows(modifiers) => (modifiers, &ARROWS[..]),
            Binding::Rows(modifiers) => (modifiers, &ROW_ARROWS[..]),
            _ => return None,
        };
        let (key, step) = arrows
            .iter()
            .find(|(key, _)| claims(&KeyboardShortcut::new(modifiers, *key), input))?;
        input.consume_shortcut(&KeyboardShortcut::new(modifiers, *key));
        Some(*step)
    }

    pub(crate) fn arrows_held(input: &InputState) -> [i32; 2] {
        let held = |key| i32::from(input.key_down(key));
        let [up, left, down, right] = CAMERA_ARROWS.map(held);
        if input.modifiers.alt || input.modifiers.command {
            [0, 0]
        } else {
            [right - left, down - up]
        }
    }

    pub(crate) fn flown(input: &InputState) -> [i32; 3] {
        let held = |key| i32::from(input.key_down(key));
        let [ahead, left, back, right] = FLY.map(held);
        let up = i32::from(EditorKey::FlyUp.held(input));
        let down = i32::from(EditorKey::FlyDown.held(input));
        [right - left, up - down, ahead - back]
    }

    /// Which numbered entry, counted from 0, a digit key pressed this frame picks.
    pub fn digit(self, input: &InputState) -> Option<usize> {
        match self.binding() {
            Binding::Digits(modifiers) => digit(input, modifiers),
            _ => None,
        }
    }

    /// Every chord the key is pressed by, for a field that hands them to it.
    pub(crate) fn chords(self) -> Vec<KeyboardShortcut> {
        match self.binding() {
            Binding::Press(chords) => chords,
            Binding::Arrows(modifiers) => chords_of(modifiers, &ARROWS),
            Binding::Rows(modifiers) => chords_of(modifiers, &ROW_ARROWS),
            Binding::Digits(_) | Binding::Hold(_) | Binding::HoldKey(_) | Binding::HoldKeys(_) => {
                Vec::new()
            }
        }
    }

    /// The key as a cap shows it.
    pub fn cap(self) -> KeyCap {
        KeyCap::text(self.name())
    }

    pub fn name(self) -> String {
        let names = ModifierNames {
            concat: " ",
            ..ModifierNames::NAMES
        };
        let mac = OperatingSystem::from_target_os() == OperatingSystem::Mac;
        let held = |modifiers: Modifiers| names.format(&modifiers, mac);
        let chord = |modifiers: Modifiers, key: &str| {
            let held = held(modifiers);
            if held.is_empty() {
                key.to_owned()
            } else {
                format!("{held} {key}")
            }
        };
        match self.binding() {
            Binding::Press(chords) => chords.first().map_or_else(String::new, |first| {
                chord(first.modifiers, key_name(first.logical_key))
            }),
            Binding::Arrows(modifiers) => chord(modifiers, "Arrows"),
            Binding::Rows(modifiers) => chord(modifiers, "↑ ↓"),
            Binding::Digits(modifiers) => {
                let digits = format!("{} – {}", key_name(DIGITS[0]), key_name(DIGITS[8]));
                chord(modifiers, &digits)
            }
            Binding::Hold(modifiers) => held(modifiers),
            Binding::HoldKey(key) => key_name(key).to_owned(),
            Binding::HoldKeys(keys) => keys.map(key_name).join(" "),
        }
    }

    pub fn scope(self) -> KeyScope {
        use EditorKey::*;
        match self {
            Search | Back | Forward | Undo | Redo | CloseTab | NextTab | KeySheet | WalkRegions
            | Larger | Smaller | PlayFromStart | PlayHere | StopPlay | TryIt | Rename | New
            | AddPart | Duplicate | Delete | Confirm | NewLine | OpenInNewTab | Cancel | Move
            | Pick | Copy | Cut | Paste | SelectAll | ToggleSelection | ExtendSelection
            | Reorder | MoveUnmarked | MarkOne | FineStep | PlayPreview | Zoom | ContextMenu => {
                KeyScope::Everywhere
            }
            Fly | FlyUp | FlyDown | MoveFaster | MoveCamera | Orbit | Pan => KeyScope::Views,
            Snapping | ListUnderPointer | ArmUnderPointer | SearchCatalogue | StoreyUp
            | StoreyDown | SelectTool | MoveTool | TurnTool | ScaleTool | TurnClockwise
            | TurnCounter | TurnScrolled | SmallerBrush | LargerBrush | Smooth | PutInSlot
            | Less | More | NextHandle | FrameSelection | Group | Ungroup | Hide | PlayDay => {
                KeyScope::Area
            }
            StepBack | StepOn | GripMove | GripTurn | AxisX | AxisY | AxisZ => KeyScope::Body,
            NextCell => KeyScope::Spreadsheet,
            AddAnswer | AnswerFields => KeyScope::Talk,
            NextMessage => KeyScope::Text,
        }
    }

    pub fn about(self) -> &'static str {
        use EditorKey::*;
        match self {
            Search => "search everything",
            Back => "back to where you were",
            Forward => "forward again",
            Undo => "undo",
            Redo => "redo",
            CloseTab => "close the tab",
            NextTab => "the next tab",
            KeySheet => "this page",
            WalkRegions => "walk the window: top bar, sections, list, page, and a page's own parts",
            Larger => "larger text",
            Smaller => "smaller text",
            PlayFromStart => "play from its own start",
            PlayHere => "try this: the page's thing, or an area where the pointer is",
            StopPlay => "stop playing",
            TryIt => "play what the thing on the page does",
            Rename => "rename what is marked",
            New => "make a new one, of the list that is open",
            AddPart => "add something to what the page is of",
            Duplicate => "duplicate what is marked",
            Delete => "delete what is marked",
            Confirm => "open, edit or place the selection",
            NewLine => "a line break in a text",
            OpenInNewTab => "open in a new tab",
            Cancel => "close a picker, a menu or a dialog",
            Move => "move",
            Pick => "pick a numbered entry",
            PutInSlot => "put the card in hand, or what is selected, in a slot of the hotbar",
            Copy => "copy",
            Paste => "paste, or pick up what was copied as a card",
            SelectAll => "select everything",
            ToggleSelection => "held while clicking: add or remove one",
            ExtendSelection => "held while clicking: select up to it",
            MoveUnmarked => "move without losing the mark",
            MarkOne => "mark one, or take its mark off",
            FineStep => "held: the finest step",
            Snapping => "snapping on or off; held: the other for as long",
            Fly => "with the right mouse button held: fly; the wheel sets how fast",
            FlyUp => "up, while flying",
            FlyDown => "down, while flying",
            MoveFaster => "held: the camera moves faster",
            MoveCamera => "move the camera",
            Orbit => "held while dragging: orbit; with the right mouse button, zoom",
            Pan => "held while dragging: pan, as the middle mouse button does",
            Zoom => "held while scrolling: zoom",
            TurnScrolled => "held while scrolling: turn the ghost",
            ContextMenu => "the menu at the cursor",
            ListUnderPointer => "held while right-clicking: list all that lies there",
            ArmUnderPointer => "held while clicking: pick up what is there, with its turn and size",
            SearchCatalogue => "search the cards",
            StoreyUp => "the storey above",
            StoreyDown => "the storey below",
            SelectTool => "no tool: only select",
            MoveTool => "move the selection",
            TurnTool => "turn the selection",
            ScaleTool => "scale the selection",
            TurnClockwise => "turn the card in hand 15° on",
            TurnCounter => "turn it 15° back",
            SmallerBrush => "a smaller brush",
            LargerBrush => "a larger brush",
            Smooth => "held while shaping the ground: smooth it",
            Less => "less of the brush's strength, the card's amount, else the selection's",
            More => "more of it",
            NextHandle => "the next handle of the selection",
            FrameSelection => "frame the selection, or the area with none",
            PlayDay => "run the day, or stop it",
            Group => "group the selection",
            Ungroup => "ungroup it",
            Hide => "hide the selection, or show it",
            Reorder => "move the row marked in a list, or in the scene, up or down",
            Cut => "cut",
            StepBack => "the playhead 10 ms back",
            StepOn => "the playhead 10 ms on",
            GripMove => "move the hand or the seat picked with the pointer",
            GripTurn => "turn the hand or the seat picked with the pointer",
            AxisX => "keep the move or turn to its x axis",
            AxisY => "keep the move or turn to its y axis",
            AxisZ => "keep the move or turn to its z axis",
            PlayPreview => "play or stop the preview",
            NextCell => "the next cell",
            AddAnswer => "add an answer to the line",
            AnswerFields => "open or close the fields of an answer",
            NextMessage => "keep the message and go on to the next",
        }
    }

    fn binding(self) -> Binding {
        use EditorKey::*;
        let plain = Modifiers::NONE;
        let command = Modifiers::COMMAND;
        let press = |modifiers: Modifiers, key: Key| {
            Binding::Press(vec![KeyboardShortcut::new(modifiers, key)])
        };
        match self {
            Search => press(command, Key::P),
            Back => press(Modifiers::ALT, Key::ArrowLeft),
            Forward => press(Modifiers::ALT, Key::ArrowRight),
            Undo => press(command, Key::Z),
            Redo => Binding::Press(vec![
                KeyboardShortcut::new(command | Modifiers::SHIFT, Key::Z),
                KeyboardShortcut::new(command, Key::Y),
            ]),
            CloseTab => press(command, Key::W),
            NextTab => press(command, Key::Tab),
            KeySheet => press(plain, Key::F1),
            WalkRegions => press(plain, Key::F10),
            Larger => Binding::Press(vec![
                KeyboardShortcut::new(command, Key::Plus),
                KeyboardShortcut::new(command, Key::Equals),
            ]),
            Smaller => press(command, Key::Minus),
            PlayFromStart => press(plain, Key::F5),
            PlayHere => press(plain, Key::F6),
            StopPlay => press(Modifiers::SHIFT, Key::F5),
            TryIt => press(plain, Key::F8),
            Rename => press(plain, Key::F2),
            New => press(command, Key::N),
            AddPart => press(command, Key::I),
            Duplicate => Binding::Press(vec![ui::keys::DUPLICATE]),
            Delete => Binding::Press(ui::keys::DELETE.to_vec()),
            Confirm => Binding::Press(vec![ui::keys::CONFIRM]),
            NewLine => press(Modifiers::SHIFT, Key::Enter),
            OpenInNewTab => press(command, Key::Enter),
            Cancel => Binding::Press(vec![ui::keys::CANCEL]),
            Move => Binding::Arrows(plain),
            MoveCamera => Binding::HoldKeys(CAMERA_ARROWS),
            MoveUnmarked => Binding::Arrows(command),
            MarkOne => press(command, Key::Space),
            Pick => Binding::Digits(plain),
            PutInSlot => Binding::Digits(command),
            Copy => press(command, Key::C),
            Paste => press(command, Key::V),
            SelectAll => press(command, Key::A),
            ToggleSelection | Zoom | ListUnderPointer => Binding::Hold(command),
            ExtendSelection | FineStep | MoveFaster | Smooth => Binding::Hold(Modifiers::SHIFT),
            TurnScrolled | Orbit | ArmUnderPointer => Binding::Hold(Modifiers::ALT),
            Pan => Binding::Hold(command | Modifiers::ALT),
            Fly => Binding::HoldKeys(FLY),
            FlyUp => Binding::HoldKey(Key::E),
            FlyDown => Binding::HoldKey(Key::Q),
            Snapping => press(plain, Key::X),
            ContextMenu => press(Modifiers::SHIFT, Key::F10),
            SelectTool => press(plain, Key::Q),
            MoveTool => press(plain, Key::W),
            TurnTool => press(plain, Key::E),
            ScaleTool => press(plain, Key::R),
            SmallerBrush => press(plain, Key::OpenBracket),
            LargerBrush => press(plain, Key::CloseBracket),
            SearchCatalogue => press(plain, Key::Slash),
            StoreyUp => press(plain, Key::PageUp),
            StoreyDown => press(plain, Key::PageDown),
            TurnClockwise => press(plain, Key::R),
            TurnCounter => press(Modifiers::SHIFT, Key::R),
            Less => press(plain, Key::Minus),
            // A layout with plus over equals types equals where no shift is held.
            More => Binding::Press(vec![
                KeyboardShortcut::new(plain, Key::Plus),
                KeyboardShortcut::new(plain, Key::Equals),
            ]),
            FrameSelection => press(plain, Key::F),
            Group => press(command, Key::G),
            Ungroup => press(command | Modifiers::SHIFT, Key::G),
            Hide => press(plain, Key::H),
            Reorder => Binding::Rows(Modifiers::ALT),
            Cut => press(command, Key::X),
            StepBack => press(plain, Key::Comma),
            StepOn => press(plain, Key::Period),
            GripMove => press(plain, Key::W),
            GripTurn => press(plain, Key::E),
            AxisX => press(plain, Key::X),
            AxisY => press(plain, Key::Y),
            AxisZ => press(plain, Key::Z),
            PlayPreview | PlayDay => press(plain, Key::F8),
            NextCell | NextHandle => press(plain, Key::Tab),
            AddAnswer | NextMessage => press(command, Key::Enter),
            AnswerFields => press(Modifiers::ALT, Key::Enter),
        }
    }
}

enum Binding {
    Press(Vec<KeyboardShortcut>),
    Arrows(Modifiers),
    /// The arrows that go up and down alone.
    Rows(Modifiers),
    Digits(Modifiers),
    Hold(Modifiers),
    HoldKey(Key),
    HoldKeys([Key; 4]),
}

const FLY: [Key; 4] = [Key::W, Key::A, Key::S, Key::D];
const CAMERA_ARROWS: [Key; 4] = [
    Key::ArrowUp,
    Key::ArrowLeft,
    Key::ArrowDown,
    Key::ArrowRight,
];
const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

type Arrow = (Key, [i32; 2]);

const ROW_ARROWS: [Arrow; 2] = [(Key::ArrowUp, [0, -1]), (Key::ArrowDown, [0, 1])];
const ARROWS: [Arrow; 4] = [
    (Key::ArrowLeft, [-1, 0]),
    (Key::ArrowRight, [1, 0]),
    ROW_ARROWS[0],
    ROW_ARROWS[1],
];

fn claims(chord: &KeyboardShortcut, input: &InputState) -> bool {
    matches(chord, input) && !outranked(chord, input)
}

fn matches(chord: &KeyboardShortcut, input: &InputState) -> bool {
    ui::keys::went_down(input, chord.logical_key, |held| {
        held.matches_logically(chord.modifiers)
    })
}

fn outranked(chord: &KeyboardShortcut, input: &InputState) -> bool {
    EditorKey::VARIANTS
        .iter()
        .flat_map(|key| match key.binding() {
            Binding::Press(chords) => chords,
            Binding::Arrows(modifiers) => chords_of(modifiers, &ARROWS),
            Binding::Rows(modifiers) => chords_of(modifiers, &ROW_ARROWS),
            _ => Vec::new(),
        })
        .any(|other| {
            other.logical_key == chord.logical_key
                && other.modifiers != chord.modifiers
                && other.modifiers.contains(chord.modifiers)
                && matches(&other, input)
        })
}

fn chords_of(modifiers: Modifiers, arrows: &[Arrow]) -> Vec<KeyboardShortcut> {
    arrows
        .iter()
        .map(|(arrow, _)| KeyboardShortcut::new(modifiers, *arrow))
        .collect()
}

fn arrow(input: &InputState, modifiers: Modifiers, arrows: &[Arrow]) -> Option<[i32; 2]> {
    arrows.iter().find_map(|(key, step)| {
        claims(&KeyboardShortcut::new(modifiers, *key), input).then_some(*step)
    })
}

fn digit(input: &InputState, modifiers: Modifiers) -> Option<usize> {
    DIGITS
        .iter()
        .position(|key| claims(&KeyboardShortcut::new(modifiers, *key), input))
}

fn key_name(key: Key) -> &'static str {
    match key {
        Key::Escape => "Esc",
        Key::Delete => "Del",
        Key::Insert => "Ins",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        other => other.symbol_or_name(),
    }
}

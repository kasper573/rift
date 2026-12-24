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
    Redo,
    CloseTab,
    NextTab,
    Back,
    Forward,
    KeySheet,
    WalkRegions,
    Larger,
    Smaller,
    PlayFromStart,
    PlayHere,
    StopPlay,
    Rename,
    New,
    Duplicate,
    Delete,
    Confirm,
    NewLine,
    OpenInNewTab,
    Cancel,
    Move,
    Pick,
    Copy,
    Paste,
    SelectAll,
    ToggleSelection,
    ExtendSelection,
    MoveUnmarked,
    MarkOne,
    FineStep,
    Unsnapped,
    Pan,
    Zoom,
    ContextMenu,
    ArmUnderPointer,
    SearchCatalogue,
    StoreyUp,
    StoreyDown,
    TurnClockwise,
    TurnCounter,
    Less,
    More,
    NextHandle,
    FrameSelection,
    PlayDay,
    Group,
    Reorder,
    Cut,
    StepBack,
    StepOn,
    GripMove,
    GripTurn,
    AxisX,
    AxisY,
    AxisZ,
    RunScript,
    PlayPreview,
    Palette,
    Outline,
    AddChoice,
    Link,
    NextCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum KeyScope {
    Everywhere,
    Area,
    Body,
    Script,
    Spreadsheet,
}

impl KeyScope {
    pub fn title(self) -> &'static str {
        match self {
            KeyScope::Everywhere => "Everywhere",
            KeyScope::Area => "Area",
            KeyScope::Body => "Body",
            KeyScope::Script => "Script",
            KeyScope::Spreadsheet => "Spreadsheet",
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
            Binding::Digits => digit(input).is_some(),
            Binding::Hold(_) | Binding::HoldKey(_) => false,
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

    /// Which numbered entry, counted from 0, a digit key pressed this frame picks.
    pub fn digit(self, input: &InputState) -> Option<usize> {
        match self.binding() {
            Binding::Digits => digit(input),
            _ => None,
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
            Binding::Digits => format!("{} – {}", key_name(DIGITS[0]), key_name(DIGITS[8])),
            Binding::Hold(modifiers) => held(modifiers),
            Binding::HoldKey(key) => key_name(key).to_owned(),
        }
    }

    pub fn scope(self) -> KeyScope {
        use EditorKey::*;
        match self {
            Search | Undo | Redo | CloseTab | NextTab | Back | Forward | KeySheet | WalkRegions
            | Larger | Smaller | PlayFromStart | PlayHere | StopPlay | Rename | New | Duplicate
            | Delete | Confirm | NewLine | OpenInNewTab | Cancel | Move | Pick | Copy | Cut
            | Paste | SelectAll | ToggleSelection | ExtendSelection | Reorder | MoveUnmarked
            | MarkOne | FineStep | Unsnapped | PlayPreview | Pan | Zoom | ContextMenu => {
                KeyScope::Everywhere
            }
            ArmUnderPointer | SearchCatalogue | StoreyUp | StoreyDown | TurnClockwise
            | TurnCounter | Less | More | NextHandle | FrameSelection | Group | PlayDay => {
                KeyScope::Area
            }
            StepBack | StepOn | GripMove | GripTurn | AxisX | AxisY | AxisZ => KeyScope::Body,
            RunScript | Palette | Outline | AddChoice | Link => KeyScope::Script,
            NextCell => KeyScope::Spreadsheet,
        }
    }

    pub fn about(self) -> &'static str {
        use EditorKey::*;
        match self {
            Search => "search everything",
            Undo => "undo",
            Redo => "redo",
            CloseTab => "close the tab",
            NextTab => "the next tab",
            Back => "back to the page before",
            Forward => "forward again",
            KeySheet => "this page",
            WalkRegions => "walk the window: top bar, sections, list, page, and a page's own parts",
            Larger => "larger text",
            Smaller => "smaller text",
            PlayFromStart => "play from its own start",
            PlayHere => "try this: the page's thing, or an area where the pointer is",
            StopPlay => "stop playing",
            Rename => "rename what is marked",
            New => "make a new one, of the list that is open",
            Duplicate => "duplicate what is marked",
            Delete => "delete what is marked, after showing its uses",
            Confirm => "open, edit or place the selection",
            NewLine => "a line break in a text",
            OpenInNewTab => "open in a new tab",
            Cancel => "close a picker, a menu or a dialog",
            Move => "move, or nudge the selection",
            Pick => "pick a numbered entry",
            Copy => "copy",
            Paste => "paste, or pick up what was copied as a card",
            SelectAll => "select everything",
            ToggleSelection => "held while clicking: add or remove one",
            ExtendSelection => "held while clicking: select up to it",
            MoveUnmarked => "move without losing the mark",
            MarkOne => "mark one, or take its mark off",
            FineStep => "held: the finest step",
            Unsnapped => "held: a finer snap, or any point",
            Pan => "held while dragging: pan",
            Zoom => "held while scrolling: zoom",
            ContextMenu => "the menu at the cursor",
            ArmUnderPointer => "pick up what is under the pointer, with its turn and size",
            SearchCatalogue => "search the cards",
            StoreyUp => "the storey above",
            StoreyDown => "the storey below",
            TurnClockwise => "turn 15° on: the ghost, else the selection",
            TurnCounter => "turn 15° back",
            Less => "less of the card's amount, else of the selection's",
            More => "more of it",
            NextHandle => "the next handle of the selection",
            FrameSelection => "frame the selection, or the area with none",
            PlayDay => "run the day, or stop it",
            Group => "group the selection",
            Reorder => "move the row marked in a list, or in the scene, up or down",
            Cut => "cut",
            StepBack => "the playhead 10 ms back",
            StepOn => "the playhead 10 ms on",
            GripMove => "move the hand or the seat picked with the pointer",
            GripTurn => "turn the hand or the seat picked with the pointer",
            AxisX => "keep the move or turn to its x axis",
            AxisY => "keep the move or turn to its y axis",
            AxisZ => "keep the move or turn to its z axis",
            RunScript => "run the script",
            PlayPreview => "play or stop the preview",
            Palette => "the palette: a node after the selection",
            Outline => "canvas · outline",
            AddChoice => "add a choice",
            Link => "link an output to a node by name",
            NextCell => "the next cell",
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
            Undo => press(command, Key::Z),
            Redo => press(command | Modifiers::SHIFT, Key::Z),
            CloseTab => press(command, Key::W),
            NextTab => press(command, Key::Tab),
            Back => press(Modifiers::ALT, Key::ArrowLeft),
            Forward => press(Modifiers::ALT, Key::ArrowRight),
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
            Rename => press(plain, Key::F2),
            New => press(command, Key::N),
            Duplicate => press(command, Key::D),
            Delete => Binding::Press(vec![
                KeyboardShortcut::new(plain, Key::Delete),
                KeyboardShortcut::new(plain, Key::Backspace),
            ]),
            Confirm => Binding::Press(vec![ui::keys::CONFIRM]),
            NewLine => press(Modifiers::SHIFT, Key::Enter),
            OpenInNewTab | AddChoice => press(command, Key::Enter),
            Cancel => Binding::Press(vec![ui::keys::CANCEL]),
            Move => Binding::Arrows(plain),
            MoveUnmarked => Binding::Arrows(command),
            MarkOne => press(command, Key::Space),
            Pick => Binding::Digits,
            Copy => press(command, Key::C),
            Paste => press(command, Key::V),
            SelectAll => press(command, Key::A),
            ToggleSelection | Zoom => Binding::Hold(command),
            ExtendSelection | FineStep => Binding::Hold(Modifiers::SHIFT),
            Unsnapped => Binding::Hold(Modifiers::ALT),
            Pan => Binding::HoldKey(Key::Space),
            ContextMenu => press(Modifiers::SHIFT, Key::F10),
            ArmUnderPointer => press(plain, Key::Q),
            SearchCatalogue => press(plain, Key::Slash),
            StoreyUp => press(plain, Key::PageUp),
            StoreyDown => press(plain, Key::PageDown),
            TurnClockwise => press(plain, Key::R),
            TurnCounter => press(Modifiers::SHIFT, Key::R),
            Less => press(plain, Key::OpenBracket),
            More => press(plain, Key::CloseBracket),
            FrameSelection => press(plain, Key::F),
            Group => press(command, Key::G),
            Reorder => Binding::Rows(Modifiers::ALT),
            Cut => press(command, Key::X),
            StepBack => press(plain, Key::Comma),
            StepOn => press(plain, Key::Period),
            GripMove => press(plain, Key::G),
            GripTurn => press(plain, Key::R),
            AxisX => press(plain, Key::X),
            AxisY => press(plain, Key::Y),
            AxisZ => press(plain, Key::Z),
            RunScript | PlayPreview | PlayDay => press(plain, Key::F8),
            Palette | NextCell | NextHandle => press(plain, Key::Tab),
            Outline => press(plain, Key::O),
            Link => press(command, Key::L),
        }
    }
}

enum Binding {
    Press(Vec<KeyboardShortcut>),
    Arrows(Modifiers),
    /// The arrows that go up and down alone.
    Rows(Modifiers),
    Digits,
    Hold(Modifiers),
    HoldKey(Key),
}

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

fn digit(input: &InputState) -> Option<usize> {
    DIGITS
        .iter()
        .position(|key| claims(&KeyboardShortcut::new(Modifiers::NONE, *key), input))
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

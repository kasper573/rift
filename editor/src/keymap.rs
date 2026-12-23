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
    SelectTool,
    ArmUnderPointer,
    SearchCatalogue,
    TakeBack,
    StoreyUp,
    StoreyDown,
    TurnClockwise,
    TurnCounter,
    WalkOverlay,
    ContoursOverlay,
    FootprintsOverlay,
    AutomaticOverlay,
    FlowOverlay,
    BrushSmaller,
    BrushLarger,
    FrameSelection,
    TopDown,
    SelectAtCursor,
    PasteInPlace,
    MakeBlueprint,
    Listen,
    HourEarlier,
    HourLater,
    TurnEarlier,
    TurnLater,
    AsAuthored,
    PlayDay,
    FilterScene,
    OpenBlueprint,
    Group,
    Ungroup,
    NewFolder,
    Reorder,
    Cut,
    Hide,
    Lock,
    ShowOnly,
    ShowEverything,
    UnlockEverything,
    PlayPause,
    StepBack,
    StepOn,
    ApexCue,
    StepCue,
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
    SceneGraph,
    Model,
    Script,
    Spreadsheet,
}

impl KeyScope {
    pub fn title(self) -> &'static str {
        match self {
            KeyScope::Everywhere => "Everywhere",
            KeyScope::Area => "Area view",
            KeyScope::SceneGraph => "Scene graph",
            KeyScope::Model => "Model and skeleton",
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
            | Delete | Confirm | NewLine | OpenInNewTab | Cancel | Move | Pick | Copy | Paste
            | SelectAll | ToggleSelection | ExtendSelection | Reorder | MoveUnmarked | MarkOne
            | FineStep | Unsnapped | PlayPreview | Pan | Zoom | ContextMenu => KeyScope::Everywhere,
            SelectTool | ArmUnderPointer | SearchCatalogue | TakeBack | StoreyUp | StoreyDown
            | TurnClockwise | TurnCounter | WalkOverlay | ContoursOverlay | FootprintsOverlay
            | AutomaticOverlay | FlowOverlay | BrushSmaller | BrushLarger | FrameSelection
            | TopDown | SelectAtCursor | PasteInPlace | MakeBlueprint | Listen | HourEarlier
            | HourLater | TurnEarlier | TurnLater | AsAuthored | PlayDay => KeyScope::Area,
            FilterScene | OpenBlueprint | Group | Ungroup | NewFolder | Cut | Hide | Lock
            | ShowOnly | ShowEverything | UnlockEverything => KeyScope::SceneGraph,
            PlayPause | StepBack | StepOn | ApexCue | StepCue | GripMove | GripTurn | AxisX
            | AxisY | AxisZ => KeyScope::Model,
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
            WalkRegions => "walk the window: top bar, sections, list, page, preview",
            Larger => "larger text",
            Smaller => "smaller text",
            PlayFromStart => "play from its own start",
            PlayHere => "play here",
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
            Paste => "paste at the cursor",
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
            SelectTool => "back to select",
            ArmUnderPointer => "arm the kind of what is under the pointer",
            SearchCatalogue => "search the catalogue",
            TakeBack => "take back the last point of a line or an outline",
            StoreyUp => "work on the storey above",
            StoreyDown => "work on the storey below",
            TurnClockwise => "turn 15° clockwise, or a house's door to the next side",
            TurnCounter => "turn 15° counterclockwise",
            WalkOverlay => "walk overlay",
            ContoursOverlay => "height contours",
            FootprintsOverlay => "footprints overlay",
            AutomaticOverlay => "what the engine worked out, dotted",
            FlowOverlay => "which way liquid runs, and how fast",
            BrushSmaller => "a smaller brush",
            BrushLarger => "a larger brush",
            FrameSelection => "frame the selection",
            TopDown => "look straight down",
            SelectAtCursor => "select what is under the keyboard cursor",
            PasteInPlace => "paste at the same spot",
            MakeBlueprint => "make a blueprint of the selection",
            Listen => "held while clicking: listen at a spot",
            HourEarlier => "show the area an hour earlier",
            HourLater => "show the area an hour later",
            TurnEarlier => "show the area as the time of day before began",
            TurnLater => "show the area as the next time of day begins",
            AsAuthored => "show the area in its authored light",
            PlayDay => "over the hour: play or pause the day",
            FilterScene => "filter the scene",
            OpenBlueprint => "open a placement's blueprint",
            Group => "group into a new folder",
            Ungroup => "ungroup",
            NewFolder => "new folder here",
            Reorder => "move the row marked in a list, or in the scene, up or down",
            Cut => "cut, to paste into the selected folder",
            Hide => "hide or show",
            Lock => "lock or unlock",
            ShowOnly => "held clicking an eye: show only this; again to restore",
            ShowEverything => "show everything",
            UnlockEverything => "unlock everything",
            PlayPause => "play or pause the clip",
            StepBack => "the playhead 10 ms back",
            StepOn => "the playhead 10 ms on",
            ApexCue => "the attack's apex here",
            StepCue => "a step here · again to take it away",
            GripMove => "move the hand's grip frame with the pointer",
            GripTurn => "turn the hand's grip frame with the pointer",
            AxisX => "keep the grip's move or turn to its x axis",
            AxisY => "keep the grip's move or turn to its y axis",
            AxisZ => "keep the grip's move or turn to its z axis",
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
            OpenInNewTab | AddChoice | OpenBlueprint => press(command, Key::Enter),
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
            Unsnapped | Listen => Binding::Hold(Modifiers::ALT),
            Pan => Binding::HoldKey(Key::Space),
            ContextMenu => press(Modifiers::SHIFT, Key::F10),
            SelectTool => press(plain, Key::V),
            ArmUnderPointer => press(plain, Key::Q),
            SearchCatalogue => press(plain, Key::Slash),
            TakeBack => press(plain, Key::Backspace),
            StoreyUp => press(plain, Key::PageUp),
            StoreyDown => press(plain, Key::PageDown),
            TurnClockwise => press(plain, Key::R),
            TurnCounter => press(Modifiers::SHIFT, Key::R),
            WalkOverlay => press(plain, Key::N),
            ContoursOverlay => press(plain, Key::H),
            FootprintsOverlay => press(Modifiers::SHIFT, Key::P),
            AutomaticOverlay => press(plain, Key::D),
            FlowOverlay => press(plain, Key::L),
            BrushSmaller => press(plain, Key::OpenBracket),
            BrushLarger => press(plain, Key::CloseBracket),
            FrameSelection => press(plain, Key::F),
            TopDown => press(plain, Key::Num7),
            FilterScene => press(command, Key::F),
            Group => press(command, Key::G),
            Ungroup => press(command | Modifiers::SHIFT, Key::G),
            NewFolder => press(command | Modifiers::SHIFT, Key::N),
            Reorder => Binding::Rows(Modifiers::ALT),
            Cut => press(command, Key::X),
            Hide => press(command | Modifiers::SHIFT, Key::H),
            Lock => press(command | Modifiers::SHIFT, Key::L),
            ShowOnly => Binding::Hold(Modifiers::ALT),
            ShowEverything => press(Modifiers::ALT | Modifiers::SHIFT, Key::H),
            UnlockEverything => press(Modifiers::ALT | Modifiers::SHIFT, Key::L),
            SelectAtCursor | PlayPause | PlayDay => press(plain, Key::Space),
            PasteInPlace => press(command | Modifiers::SHIFT, Key::V),
            MakeBlueprint => press(command | Modifiers::ALT, Key::B),
            HourEarlier => press(plain, Key::Comma),
            HourLater => press(plain, Key::Period),
            TurnEarlier => press(Modifiers::SHIFT, Key::Comma),
            TurnLater => press(Modifiers::SHIFT, Key::Period),
            AsAuthored => press(plain, Key::Backslash),
            StepBack => press(plain, Key::Comma),
            StepOn => press(plain, Key::Period),
            ApexCue => press(plain, Key::A),
            StepCue => press(plain, Key::S),
            GripMove => press(plain, Key::G),
            GripTurn => press(plain, Key::R),
            AxisX => press(plain, Key::X),
            AxisY => press(plain, Key::Y),
            AxisZ => press(plain, Key::Z),
            RunScript | PlayPreview => press(plain, Key::F8),
            Palette | NextCell => press(plain, Key::Tab),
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

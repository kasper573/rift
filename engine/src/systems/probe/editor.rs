//! What the editor's probe speaks: the questions a driver asks a running editor, each answered by
//! a frame after it with one JSON line, and the answers. Window positions are the window's logical
//! pixels; ground positions are metres on the ground of the area the stage shows.

use bevy::math::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::VariantArray;

use super::{ProbeInput, ProbeUiElement};
use crate::core::math::{MatrixSchema, Offset, Pos, PosSchema, Rect, RectSchema, Size, SizeSchema};
use crate::core::render::world::OnItsWay;
use crate::core::units::{Bytes, HourOfDay, Meters, Millis, Radians, Seconds, WindowPx};
use crate::core::work::ProbeWork;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum EditorFrameQuestion {
    /// Answered with an [`EditorSnapshot`] of a frame after the question.
    Snapshot,
    /// Answered with a [`super::ProbeGlance`] at a frame after the question, which tells no view.
    Glance,
    /// Answered with an [`EditorStageGlance`] of a frame after the question: the stage alone,
    /// without the interface a snapshot reads, which costs the frame it is read in.
    Stage,
    /// The frames drawn after frame `since`, as far as they have settled. Answered with
    /// [`super::ProbeFrames`].
    Frames { since: u32 },
    /// Answered with the [`EditorTrees`] a frame after the question drew.
    TreeRows,
    /// Where each of `spots`, points on the ground of the area the stage shows, shows in the
    /// window in a frame after the question: none for one out of the stage's viewport, and
    /// none at all while no stage shows. Answered with a list as long as `spots`.
    Spots {
        #[schemars(with = "Vec<PosSchema>")]
        spots: Vec<Pos<Meters>>,
    },
    /// What the editor measured of itself beside its frames, as a client tells it. Answered with
    /// [`super::ProbeMeasures`].
    Measures {
        #[serde(default)]
        systems: bool,
    },
}

/// One frame of the editor.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSnapshot {
    pub frame: u32,
    pub input: ProbeInput,
    #[schemars(with = "Option<SizeSchema>")]
    pub screen: Option<Size<WindowPx>>,
    /// The graphics adapter the editor draws with, by the name its driver gives it.
    pub adapter: Option<String>,
    /// What the interface shows: text, icons, fields and sliders, less what is scrolled or clipped
    /// out of sight.
    pub ui: Vec<ProbeUiElement>,
    /// Where the interface takes the pointer: each rect edges included, as egui hit-tests.
    #[schemars(with = "Vec<RectSchema>")]
    pub covered: Vec<Rect<WindowPx>>,
    /// Whether a menu is open over the interface.
    pub menu_open: bool,
    /// The regions the window is parted into that show, in the order the keys walk them.
    pub regions: Vec<EditorRegionShown>,
    /// What the game open is called.
    pub game: Option<String>,
    /// How large everything in the window is drawn, as a share of its usual size.
    pub text_size: f32,
    /// The tabs of the open pages, in their order.
    pub tabs: Vec<EditorTab>,
    /// The sections of the rail, in their order.
    pub sections: Vec<EditorSectionShown>,
    /// The list the list panel shows, when it shows one rather than an area's scene.
    pub list: Option<EditorListShown>,
    /// What the top bar says of the game open.
    pub top_bar: Option<EditorTopBar>,
    /// The name being typed on the page in front, while one is.
    pub naming: Option<EditorNaming>,
    /// What the page in front says its thing needs before the game can start.
    pub needs: Option<String>,
    /// The lines of the problems page in sight, while it is in front.
    pub problems: Vec<EditorProblem>,
    /// What the page in front shows of the thing it is about, when it is about one.
    pub thing: Option<EditorThing>,
    /// What the page in front shows of the things it is about, when it is about several.
    pub several: Option<EditorSeveral>,
    /// The table in front, when the page is one.
    pub table: Option<EditorTable>,
    /// The skill tree of the class in front.
    pub tree: Option<EditorSkillTree>,
    /// The line under the top bar, while it tells something.
    pub line: Option<EditorLine>,
    /// The menu or the list to choose from that is open, the last opened of several.
    pub menu: Option<EditorMenu>,
    /// The list a box of the page opened to pick what it names from, while one is open.
    pub picker: Option<EditorPicker>,
    /// The boxes expressions are typed in, on the page in front.
    pub formulas: Vec<EditorFormulaLine>,
    /// The lines of a talk whose boxes show.
    pub talk_lines: Vec<EditorTalkLine>,
    /// The play of what the thing on the page in front does, where the page has one.
    pub player: Option<EditorBehaviourPlayer>,
    /// The box what is searched for is typed in.
    pub search_box: Option<EditorSearchBox>,
    /// What answers the search box, while its answers show.
    pub search: Option<EditorSearch>,
    /// The place the page in front was opened at, until the designer goes on from it.
    pub marked: Option<EditorMarkedPlace>,
    /// What has the keyboard.
    pub keyboard: EditorKeyboard,
    /// The stage of the area or saved group view in front, when one shows.
    pub stage: Option<EditorStage>,
    /// The catalogue of the view in front, when it shows.
    pub catalogue: Option<EditorCatalogue>,
    /// The strips of time in sight, in reading order.
    pub timelines: Vec<EditorTimeline>,
    /// The row of spells the page in front draws, when it is a weather's.
    pub spells: Option<EditorSpells>,
    /// The sounds the editor plays, the first begun first.
    pub sounding: Vec<EditorSounding>,
    /// The files dragged over the window from another program, while any are.
    pub dragged: Option<EditorDragged>,
    /// What the page in front shows of a thing on a stage of its own, when it does.
    pub preview: Option<EditorPreview>,
    /// The strip of the clip the preview plays, when it shows.
    pub strip: Option<EditorStrip>,
    /// The button that opens a model of the thing in front in another program, when it shows.
    pub model_files: Option<EditorModelFiles>,
    /// What the page in front says of the models another program saved, in reading order.
    pub model_cards: Vec<EditorModelCard>,
    /// The sheet of what a model just brought in becomes, while it is open.
    pub import_sheet: Option<EditorImportSheet>,
    /// Where the look in front is copied and another pasted, when it shows.
    pub look_paste: Option<EditorLookPaste>,
    /// The names a paste asks about before it writes anything, while it does.
    pub paste_asked: Vec<EditorPastedName>,
    /// The groups of pieces a dragged piece can be let go on, while one is dragged.
    pub drop_groups: Vec<EditorDropGroup>,
    pub scenery: EditorScenery,
    /// How many views' sceneries have yet to stand what their sight takes in.
    pub sceneries_standing: u32,
    /// What the views draw that is still on its way to standing.
    pub on_its_way: OnItsWay,
    /// The work under way as the last frame ended, the earliest step first.
    pub work: Vec<ProbeWork>,
    /// Whether the editor is busy with work the interface waits on, such as opening a folder.
    pub busy: bool,
    /// Whether the editor is still loading the folder to check the edits made since it last loaded:
    /// an edit the folder doesn't load with is taken back then, with the edits after it.
    pub checking: bool,
    /// Whether an edit made on a stage is still on its way into the files: a stroke of the brush
    /// whose ground is still being read, or a flood still spreading.
    pub laying: bool,
    /// The rows selected, as the scene tree names them.
    pub selected: Vec<String>,
    /// Every edit undo and redo step through, in words, the first made first: the first
    /// `undoable` of them stand, so the last of those is what undo takes back next, and the one
    /// after it what redo makes again.
    pub steps: Vec<String>,
    /// How many edits undo and redo would step through.
    pub undoable: usize,
    pub redoable: usize,
    /// What the editor holds on the GPU, in buffers and textures.
    pub gpu_memory: Bytes,
}

/// A region of the window, which the keys walk between.
#[derive(
    Serialize, Deserialize, JsonSchema, VariantArray, Clone, Copy, Debug, PartialEq, Eq, Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum EditorRegion {
    TopBar,
    /// The message under the top bar.
    Line,
    /// The sections.
    Rail,
    List,
    Page,
    /// What stands beside a page and shows the thing it is about.
    Preview,
    /// The row of controls over a stage.
    Strip,
    Stage,
    /// The cards under a stage.
    Catalogue,
    /// What stands beside a stage and holds what is selected or in hand.
    Panel,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorRegionShown {
    pub region: EditorRegion,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTab {
    pub title: String,
    /// The file of the game folder its page is about, when it is about one.
    pub file: Option<String>,
    pub front: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSectionShown {
    pub title: String,
    pub lit: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// The page of a thing of the game: what stands at its head, and its fields.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorThing {
    /// Its file in the game folder.
    pub path: String,
    /// Its kind, by the name its files end with.
    pub kind: String,
    pub name: String,
    /// What it is based on, for a kind that can be.
    pub based_on: Option<EditorBasedOn>,
    /// The things based on it, by their files.
    pub bases: Vec<String>,
    /// How many of its values come from what it is based on, in words.
    pub inherits: Option<String>,
    /// The button that adds a part, while it is in sight.
    #[schemars(with = "Option<RectSchema>")]
    pub add: Option<Rect<WindowPx>>,
    /// The headings of a page longer than its window, in their order, with no area while they are
    /// behind their button.
    pub legend: Vec<EditorLegendEntry>,
    /// The button that opens the headings, on a page with no room to show them beside its fields.
    #[schemars(with = "Option<RectSchema>")]
    pub legend_button: Option<Rect<WindowPx>>,
    /// The fields and the cards of the page in reading order, those scrolled out of sight with no
    /// area.
    pub fields: Vec<EditorField>,
    /// The lists of the page drawn, in reading order.
    pub lists: Vec<EditorFieldList>,
    /// For the page of what every thing of the kind starts from, how many things there are of it.
    pub starts: Option<usize>,
    /// Where it appears, a group under each heading its kind has: none for a kind that says
    /// nowhere.
    pub appears: Vec<EditorAppearsGroup>,
    /// The button that plays the game ready to try it, for a kind that can be tried.
    pub try_this: Option<EditorTryThis>,
}

/// The things a thing appears in under one heading of its page.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorAppearsGroup {
    pub title: String,
    /// What the group says in place of rows.
    pub said: Option<String>,
    pub rows: Vec<EditorAppearance>,
    /// The buttons that put the thing in one more.
    pub adds: Vec<EditorLineButton>,
}

/// One thing another appears in.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorAppearance {
    /// Its file in the game folder.
    pub path: String,
    pub name: String,
    /// How the thing appears there, in words.
    pub note: String,
    /// What opens its page, with no area while it is scrolled out of sight.
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// For a row put there from this page, the boxes it stays open with.
    pub open: Option<EditorOpenAppearance>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorOpenAppearance {
    /// The chip that picks another thing for the row to be in.
    #[schemars(with = "RectSchema")]
    pub pick: Rect<WindowPx>,
    pub count: Option<u32>,
    #[schemars(with = "Option<RectSchema>")]
    pub count_box: Option<Rect<WindowPx>>,
    /// How often, in percent.
    pub chance: Option<f32>,
    #[schemars(with = "Option<RectSchema>")]
    pub chance_box: Option<Rect<WindowPx>>,
    /// For how long, for a row that gives a status: none while its box is empty.
    pub lasts: Option<Seconds>,
    #[schemars(with = "Option<RectSchema>")]
    pub lasts_box: Option<Rect<WindowPx>>,
    #[schemars(with = "RectSchema")]
    pub remove: Rect<WindowPx>,
}

/// The button that plays the game ready to try the thing of a page.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTryThis {
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// Why the thing can't be tried, when it can't.
    pub refused: Option<String>,
}

/// The page of several things marked together: an edit there reaches each of them.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSeveral {
    /// The kind they are of: none where they are of different ones, which have no field in common.
    pub kind: Option<String>,
    pub title: String,
    pub files: Vec<String>,
    #[schemars(with = "RectSchema")]
    pub delete: Rect<WindowPx>,
    #[schemars(with = "RectSchema")]
    pub duplicate: Rect<WindowPx>,
    /// What pastes the look copied last on all of them, where they are of a kind that has one.
    #[schemars(with = "Option<RectSchema>")]
    pub paste_look: Option<Rect<WindowPx>>,
    #[schemars(with = "Option<RectSchema>")]
    pub add: Option<Rect<WindowPx>>,
    pub fields: Vec<EditorField>,
}

/// A class's skill tree: its skills, each in the cell it stands in, and where the cells are drawn.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSkillTree {
    pub nodes: Vec<EditorSkillNode>,
    /// The middle of the first cell of the first row, and of the second cell of the second.
    #[schemars(with = "[PosSchema; 2]")]
    pub cells: [Pos<WindowPx>; 2],
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSkillNode {
    /// What its skill is called.
    pub name: String,
    /// The column and the row it stands at, a half between two.
    pub cell: [f32; 2],
    pub picked: bool,
    /// Where it is drawn, while it is in sight.
    #[schemars(with = "Option<RectSchema>")]
    pub rect: Option<Rect<WindowPx>>,
}

/// The table of a kind, or one of the tables of the game's rules: the rows, columns and cells in
/// sight.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTable {
    /// The kind of its rows.
    pub kind: String,
    pub title: String,
    /// How many rows it shows, and how many there are.
    pub shown: usize,
    pub total: usize,
    pub columns: Vec<EditorTableColumn>,
    pub rows: Vec<EditorTableRow>,
    pub cells: Vec<EditorTableCell>,
    /// The handle that fills more cells with the marked ones.
    #[schemars(with = "Option<RectSchema>")]
    pub handle: Option<Rect<WindowPx>>,
    /// What is marked, in numbers.
    pub foot: Option<String>,
    pub filters: Vec<EditorTableFilter>,
    #[schemars(with = "Option<RectSchema>")]
    pub add_filter: Option<Rect<WindowPx>>,
    /// The filter being made or changed, while one is.
    pub filter_form: Option<EditorFilterForm>,
    /// The list of all there is to show in columns.
    #[schemars(with = "Option<RectSchema>")]
    pub pick_columns: Option<Rect<WindowPx>>,
    #[schemars(with = "Option<RectSchema>")]
    pub work_out: Option<Rect<WindowPx>>,
    /// The box a formula is typed in, while one is.
    #[schemars(with = "Option<RectSchema>")]
    pub formula: Option<Rect<WindowPx>>,
    /// What makes one more row.
    #[schemars(with = "Option<RectSchema>")]
    pub new: Option<Rect<WindowPx>>,
    /// Each text a row's old name is still written in after a rename.
    pub also_written: Vec<EditorWrittenText>,
    #[schemars(with = "Option<RectSchema>")]
    pub change_ticked: Option<Rect<WindowPx>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTableColumn {
    /// What it goes by among the columns, whatever it is headed.
    pub id: String,
    pub title: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTableRow {
    /// The path of the thing it is.
    pub path: String,
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTableCell {
    /// The row and the column it is of, by the path of the one and the id of the other.
    pub row: String,
    pub column: String,
    pub text: String,
    /// What it would hold once what is typed is taken.
    pub becomes: Option<String>,
    pub inherited: bool,
    pub marked: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A filter of a table, as its chip says it: a press on it changes it, and its cross takes it off.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTableFilter {
    pub said: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    #[schemars(with = "RectSchema")]
    pub cross: Rect<WindowPx>,
}

/// A filter being made or changed.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorFilterForm {
    /// What the column it narrows by is called.
    pub column: String,
    /// The box that picks another column.
    #[schemars(with = "RectSchema")]
    pub columns: Rect<WindowPx>,
    pub tests: Vec<EditorFilterTest>,
    /// The box of what the cells are held against, where the test takes that.
    #[schemars(with = "Option<RectSchema>")]
    pub value: Option<Rect<WindowPx>>,
    /// The button that takes the filter.
    #[schemars(with = "RectSchema")]
    pub take: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorFilterTest {
    pub said: String,
    pub picked: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A name in a paste that nothing goes by.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPastedName {
    pub text: String,
    /// What it could be of: a column of the table, or the body that lacks it.
    pub of: String,
    /// The answer given to it, none until one is.
    pub answer: Option<EditorPasteAnswer>,
    /// Where it is answered, in reading order: the box that picks what stands for it and the button
    /// that leaves it out, or once it is left out the cross that takes that back.
    #[schemars(with = "Vec<RectSchema>")]
    pub answers: Vec<Rect<WindowPx>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorPasteAnswer {
    /// What stands for it, as it is called.
    Another(String),
    LeftOut,
}

/// A text a renamed row's old name is still written in.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorWrittenText {
    pub text: String,
    pub ticked: bool,
    #[schemars(with = "RectSchema")]
    pub tick: Rect<WindowPx>,
}

/// A list of values on a page, by the heading it stands under.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorFieldList {
    pub pointer: String,
    pub heading: String,
    pub rows: Vec<EditorFieldListRow>,
    /// The row that adds one more, while it is in sight.
    #[schemars(with = "Option<RectSchema>")]
    pub add: Option<Rect<WindowPx>>,
}

/// A row of a list of values, one scrolled out of sight with no area.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorFieldListRow {
    pub pointer: String,
    /// What it holds, in a sentence.
    pub said: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// Whether its card is open, for a row that folds.
    pub open: Option<bool>,
    /// Whether it is the row at hand, which the keys act on.
    pub marked: bool,
    /// What carries it to another place in the list.
    #[schemars(with = "Option<RectSchema>")]
    pub grip: Option<Rect<WindowPx>>,
    #[schemars(with = "Option<RectSchema>")]
    pub copy: Option<Rect<WindowPx>>,
    #[schemars(with = "Option<RectSchema>")]
    pub remove: Option<Rect<WindowPx>>,
    /// What it is as a step, for a row of an outline of steps.
    pub step: Option<EditorStepRow>,
}

/// A row of an outline of steps, beyond what every row of a list tells.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStepRow {
    /// How many lists it stands within: 0 for a row under a heading.
    pub depth: usize,
    /// The word files write the step with: none for a row of a step's own list, such as an answer.
    pub kind: Option<String>,
    /// What stands at the right of the row.
    pub beside: String,
    /// What it can't do without and hasn't, in words.
    pub lacks: Option<String>,
    /// Why the game refuses it as it stands.
    pub refused: Option<String>,
    /// Whether a play of the page is at it.
    pub running: bool,
}

/// The chip that says what a thing is based on, and picks it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorBasedOn {
    /// The file of the thing it is based on.
    pub path: Option<String>,
    pub text: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// The cross that makes it stand alone.
    #[schemars(with = "Option<RectSchema>")]
    pub off: Option<Rect<WindowPx>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorLegendEntry {
    pub title: String,
    pub in_view: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorField {
    /// Its place in the thing's file, as a JSON pointer.
    pub pointer: String,
    pub label: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub state: EditorFieldState,
    /// Its value as its box or its card says it: of an empty one, what its box says empty means.
    pub value: Option<String>,
    /// On the page of what every thing of a kind starts from, how many take the value from there.
    pub uses: Option<EditorDefaultUse>,
    /// Why what was typed in it can't be, while it can't.
    pub refused: Option<String>,
    /// The mark beside it that takes its value off or brings the inherited one back.
    #[schemars(with = "Option<RectSchema>")]
    pub mark: Option<Rect<WindowPx>>,
    /// The button beside it that gives it to all of several things, or takes the value offered.
    #[schemars(with = "Option<RectSchema>")]
    pub offer: Option<Rect<WindowPx>>,
}

/// How many things of a kind take a value from what they all start from, and how many say their
/// own.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorDefaultUse {
    pub taken: usize,
    pub own: usize,
}

/// Where the value of a field comes from.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum EditorFieldState {
    /// The thing states it, over nothing.
    Own,
    /// The thing states it over what it would inherit: `back` says which value returns.
    Changed {
        back: String,
    },
    Inherited {
        from: String,
    },
    /// The thing states that it has none, though what it inherits from has.
    TakenOff {
        gone: String,
    },
    Needed,
    Empty,
    /// Several things hold different ones, as `said` sums up.
    Mixed {
        said: String,
    },
    /// Only some of several things have it, as `said` counts them, and those may hold different
    /// ones.
    HeldBySome {
        said: String,
        mixed: bool,
    },
    /// What every thing starts from must state it and doesn't: `offered` is whether the starter's
    /// has a value to take.
    Lacking {
        offered: bool,
    },
    /// Every thing states its own, so what they all start from states none.
    EachItsOwn {
        said: String,
    },
}

/// A strip of time: the layers of an effect, or the keys of a value that changes over time.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTimeline {
    /// What it shows of the thing's file, as a JSON pointer.
    pub pointer: String,
    pub lasts: Seconds,
    pub playhead: Seconds,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    #[schemars(with = "RectSchema")]
    pub playhead_rect: Rect<WindowPx>,
    pub rows: Vec<EditorTimelineRow>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTimelineRow {
    /// What the row shows of the thing's file, as a JSON pointer.
    pub pointer: String,
    pub name: String,
    /// Whether its fields are open under the strip.
    pub open: bool,
    /// Whether the preview shows it.
    pub seen: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// The eye that hides it in the preview.
    #[schemars(with = "Option<RectSchema>")]
    pub eye: Option<Rect<WindowPx>>,
    pub bar: Option<EditorTimelineBar>,
    pub keys: Vec<EditorTimelineKey>,
    /// The stretches of a row that holds several one after another, each saying what it is.
    pub spans: Vec<EditorTimelineSpan>,
}

/// One stretch of a row of a strip of time, with what it says: the spell that holds over it, or
/// how hard it rains.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTimelineSpan {
    pub from: Seconds,
    pub to: Seconds,
    pub said: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// The row of a weather's spells as its page draws it: each spell a numbered chip in the
/// weather's order, and the arrows from the chosen one to those that may follow it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSpells {
    /// Where the spells stand in the weather's file, as a JSON pointer.
    pub pointer: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub spells: Vec<EditorSpell>,
    pub arrows: Vec<EditorSpellArrow>,
    /// The button that adds a spell.
    #[schemars(with = "RectSchema")]
    pub add: Rect<WindowPx>,
    /// Whether the row has the keyboard, so its keys choose, move, rename and remove.
    pub focused: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSpell {
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// Whether it is the one whose arrows and values show.
    pub chosen: bool,
    /// The cross that removes it, on the chosen one of several.
    #[schemars(with = "Option<RectSchema>")]
    pub remove: Option<Rect<WindowPx>>,
}

/// An arrow from the chosen spell to one that may follow it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSpellArrow {
    /// The spell it points at, by its place among the spells, counted from 0.
    pub to: usize,
    pub share: f32,
    /// How likely the share makes it to follow, of a hundred.
    pub percent: f32,
    /// Where its share and percent are written.
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTimelineBar {
    pub from: Seconds,
    pub to: Seconds,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTimelineKey {
    pub at: Seconds,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A sound the editor plays.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSounding {
    /// The sound or the clip in the game folder, or the folder of letters a line is spoken with.
    pub path: String,
    /// How long ago it began.
    pub since: Seconds,
}

/// Files another program has the pointer drag over the window. Where over it they are isn't
/// known: the window system tells of them alone.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorDragged {
    /// The names of the files.
    pub files: Vec<String>,
    /// What letting go of them does.
    pub drop: EditorDrop,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditorDrop {
    /// It becomes the model of the prop whose page is in front.
    ReplacesModel { prop: String },
    /// They come in as what the body whose page is in front is made of.
    MakesUpBody { body: String },
    /// It becomes the body of the creature whose page is in front.
    BecomesBodyOf { creature: String },
    /// They fill the set of letters in a folder: the one in front, or the one the creature in front
    /// speaks with.
    FillsLetters { folder: String },
    /// It becomes the clip of the sound whose page is in front, which has none.
    BecomesClipOf { sound: String },
    /// The models among them are still being read, so what they become isn't known yet.
    Read,
    /// They become a new body.
    BecomesBody,
    /// Each becomes a new prop.
    BecomesProps,
    /// This many of them don't come in, the first of them called `name`.
    Refused {
        count: usize,
        name: String,
        why: String,
    },
    /// They are imported into a folder of the game.
    ComesIn { folder: String },
}

/// The list open in the list panel. Its rows are the tree of its name among the [`EditorTrees`].
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorListShown {
    /// The kind it holds, which its tree goes by.
    pub name: String,
    pub title: String,
    /// How many things it holds, whatever the filter leaves in sight.
    pub count: usize,
    pub filter: String,
    /// Whether it shows only what nothing in the game leads to.
    pub only_unused: bool,
    /// Whether it shows only what lacks something the game doesn't start without.
    pub only_lacking: bool,
    /// The folders its rows stand in groups by.
    pub groups: Vec<String>,
    #[schemars(with = "RectSchema")]
    pub title_rect: Rect<WindowPx>,
    /// Where what narrows it is typed.
    #[schemars(with = "RectSchema")]
    pub filter_rect: Rect<WindowPx>,
    /// The button that opens its table.
    #[schemars(with = "Option<RectSchema>")]
    pub table: Option<Rect<WindowPx>>,
    /// The button that makes one more.
    #[schemars(with = "Option<RectSchema>")]
    pub new: Option<Rect<WindowPx>>,
    /// What narrows it at a press.
    pub chips: Vec<EditorListChip>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorListChip {
    pub label: String,
    /// Whether it narrows the list now.
    pub on: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTopBar {
    pub saved: EditorSaved,
    /// How many things keep the game from being played, however much each lacks.
    pub stops: usize,
    /// How many things are worth a look, though they stop nothing.
    pub to_look_at: usize,
    pub play: EditorPlay,
    /// How many edits the running game was started without.
    pub edits_not_played: usize,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorSaved {
    #[default]
    /// Everything done to the game is on disk.
    Saved,
    /// It is being checked or written.
    Saving,
    /// It can't be written; the line says why.
    NotSaved,
    /// Another editor holds the game, so nothing is written to it.
    ReadOnly,
}

/// How playing the game from the editor stands.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorPlay {
    #[default]
    Stopped,
    Starting,
    Playing,
    Stopping,
}

/// What the editor tells its designer: the newest message, with what can be done about it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorLine {
    pub text: String,
    /// Whether it tells of something refused or gone wrong.
    pub alarming: bool,
    /// Its buttons, the cross that closes it last.
    pub buttons: Vec<EditorLineButton>,
    /// How many messages wait behind it.
    pub waiting: usize,
    /// The places it tells of, while they are unfolded under it.
    pub places: Vec<EditorLinePlace>,
}

/// A thing the line tells of: one that named what was deleted, or one an edit of several reached.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorLinePlace {
    /// The file it is in, which a click on the place opens.
    pub file: String,
    pub name: String,
    /// What became of it there.
    pub left: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// The name being typed on the page in front.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorNaming {
    pub name: String,
    /// The path the file of a new thing gets, which can be typed over.
    pub path: Option<String>,
    /// Why the name can't be, once it was tried.
    pub problem: Option<String>,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    #[schemars(with = "Option<RectSchema>")]
    pub path_rect: Option<Rect<WindowPx>>,
}

/// A line of the problems page: what is wrong with one thing.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorProblem {
    /// The file it is about.
    pub thing: String,
    pub name: String,
    /// The fields it is about, in words.
    pub fields: Vec<String>,
    pub sentence: String,
    /// Whether it keeps the game from being played.
    pub stops: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// What mends it, where one thing does.
    pub button: Option<EditorLineButton>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorLineButton {
    pub label: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// An open menu or list to choose from, with the rows in sight.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorMenu {
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub rows: Vec<EditorMenuRow>,
    /// For a menu that adds a row to an outline of steps, the list it adds to and what it offers.
    pub adds: Option<EditorAddMenu>,
}

/// What a menu that adds a row to an outline of steps offers, under its headings.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorAddMenu {
    /// The list it adds to, as a JSON pointer into the file of the thing the page is about: empty
    /// for the menu of headings.
    pub list: String,
    pub groups: Vec<EditorAddGroup>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorAddGroup {
    /// Its heading: empty for a menu with none.
    pub title: String,
    pub rows: Vec<EditorAddRow>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorAddRow {
    pub title: String,
    pub about: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// Why it can't be added here, for a row that is grey.
    pub grey: Option<String>,
}

/// A box an expression is typed in.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorFormulaLine {
    pub pointer: String,
    /// What stands on it, as it is typed.
    pub text: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// The mark beside it that explains it.
    #[schemars(with = "RectSchema")]
    pub help: Rect<WindowPx>,
    /// Whether it has the keyboard.
    pub typing: bool,
    /// The signatures of what it offers to go on with, while it is typed in.
    pub offers: Vec<String>,
    /// What it comes to: at each rank on a skill's page, and elsewhere where it names nothing of
    /// the game.
    pub result: Option<String>,
    /// The stretch that doesn't read.
    pub wrong: Option<EditorWrongStretch>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorWrongStretch {
    /// Where it begins and ends, in bytes of the text.
    pub from: usize,
    pub to: usize,
    pub said: String,
}

/// A line of a talk as its box shows it, tags and all.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTalkLine {
    pub pointer: String,
    pub text: String,
    /// Where the mark of each pause in it stands, in the order they come.
    #[schemars(with = "Vec<RectSchema>")]
    pub pauses: Vec<Rect<WindowPx>>,
}

/// The play of what the thing on a page does.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorBehaviourPlayer {
    /// Its buttons, such as the one that goes a step on.
    pub buttons: Vec<EditorPlayerButton>,
    /// The row it is at, as a JSON pointer into the file of the thing the page is about.
    pub at: Option<String>,
    /// The conversation it is in.
    pub conversation: Option<EditorConversation>,
}

/// A button of a play, by the word on it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPlayerButton {
    pub label: String,
    /// Where it stands, whether it shows there or is scrolled out of sight.
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub shows: bool,
}

/// A conversation as a play shows it: who speaks, the line on show, and once the last line shows
/// the answers, by their number.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorConversation {
    pub speaker: String,
    pub line: String,
    /// Whether the line still types out: the key that goes on shows it whole first, and the
    /// answers wait for it.
    pub typing: bool,
    pub answers: Vec<String>,
    /// Whether it has the keys, so that the game's own go on in it.
    pub has_keys: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorMenuRow {
    pub text: String,
    /// Whether it is the one chosen, or the one the pointer or the keyboard is on.
    pub lit: bool,
    /// For a row that can't be chosen, why, as far as the menu says.
    pub refused: Option<String>,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// The list a box opens to pick what it names from.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPicker {
    /// The value it is for, as a JSON pointer into the file of the thing the page is about.
    pub pointer: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// Where what narrows it is typed.
    #[schemars(with = "RectSchema")]
    pub search: Rect<WindowPx>,
    pub typed: String,
    /// The first line, which makes a new thing or takes a file, where it is in sight.
    pub new: Option<EditorPickerRow>,
    /// The headings its rows stand under, in their order.
    pub groups: Vec<EditorSearchGroup>,
    /// The rows in sight.
    pub rows: Vec<EditorPickerRow>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPickerRow {
    /// The heading it stands under.
    pub group: Option<String>,
    pub name: String,
    /// What tells it from the others of its name, where some share it.
    pub apart: Option<String>,
    /// The file it stands for.
    pub file: Option<String>,
    /// Whether confirming picks it.
    pub lit: bool,
    /// Why it can't be picked, where it can't.
    pub refused: Option<String>,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSearchBox {
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub text: String,
    /// Whether its answers show.
    pub open: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSearch {
    pub text: String,
    /// Every heading answers stand under, in their order.
    pub groups: Vec<EditorSearchGroup>,
    /// The answers in sight, in reading order.
    pub answers: Vec<EditorSearchAnswer>,
}

/// A place in a file of the game folder, by a JSON pointer: empty for the file as a whole.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct EditorPlace {
    pub file: String,
    pub pointer: String,
}

/// What the page in front marks: the place it was opened at, once the page has come to it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorMarkedPlace {
    pub place: EditorPlace,
    /// Where the window shows the mark: nowhere for a thing in the world, which the page selects
    /// instead.
    #[schemars(with = "Option<RectSchema>")]
    pub rect: Option<Rect<WindowPx>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSearchGroup {
    pub name: String,
    /// How many answers there are of the sort, shown or not.
    pub count: usize,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSearchAnswer {
    /// The heading it stands under.
    pub group: String,
    pub name: String,
    /// What it answers with, where that isn't its name: a text a player reads, or a row of a list
    /// in words.
    pub said: Option<String>,
    /// What it is and where it stands.
    pub detail: String,
    /// The kind of thing it is or is in, by the word for one.
    pub kind: Option<String>,
    /// Where confirming it leads: nowhere for a command.
    pub place: Option<EditorPlace>,
    /// Whether confirming opens it.
    pub lit: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorKeyboard {
    /// The region of the window what has the keys stands in.
    pub region: Option<EditorRegion>,
    /// What the control that has them is called.
    pub control: Option<String>,
}

/// The stage in front and how its scenery stands, at one frame of the editor.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStageGlance {
    pub frame: u32,
    pub input: ProbeInput,
    /// The stage of the area or saved group view in front, when one shows.
    pub stage: Option<EditorStage>,
    pub scenery: EditorScenery,
}

/// The stage of an area or a saved group: where it shows in the window, how its camera projects the
/// ground into it, and where what the stage holds shows.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStage {
    #[schemars(with = "RectSchema")]
    pub viewport: Rect<WindowPx>,
    /// How a world point lands in the window, told from `origin`: east and south of it, and its
    /// height.
    #[schemars(with = "MatrixSchema")]
    pub view_proj: Mat4,
    /// Where on the ground the stage tells points from.
    #[schemars(with = "PosSchema")]
    pub origin: Pos<Meters>,
    #[schemars(with = "PosSchema")]
    pub target: Pos<Meters>,
    pub yaw: Radians,
    pub pitch: Radians,
    pub distance: Meters,
    /// The farthest the camera may draw back.
    pub farthest: Meters,
    /// What the stage holds nearest the middle of its viewport, each where it shows.
    pub marks: Vec<EditorStageMark>,
    /// The row of the scene tree a click at the pointer picks, when the pointer is over the stage.
    pub picked: Option<String>,
    /// The ground under the pointer, when the pointer is over the stage.
    #[schemars(with = "Option<PosSchema>")]
    pub pointer: Option<Pos<Meters>>,
    pub drawing: EditorDrawing,
    /// The handles of what is selected, each where it is dragged.
    pub handles: Vec<EditorHandle>,
    /// The pins that stand on the stage, each where it is pressed.
    pub pins: Vec<EditorStagePin>,
    /// The controls of the strip over the stage, in reading order.
    pub strip: Vec<EditorStripControl>,
    /// What is painted over the picture, each by the name its tick bears.
    pub shows: Vec<String>,
    /// The ticks of what can be painted over the picture, while their list is open.
    pub show_ticks: Vec<EditorStripControl>,
    /// The hour of the day the picture is seen at: none as it is in play.
    pub hour: Option<HourOfDay>,
    /// The spell of weather the picture is seen in, by its name.
    pub spell: Option<String>,
    /// How many things of the scene are hidden.
    pub hidden: usize,
    /// The line under the stage, as it reads.
    pub readout: String,
}

/// What is being drawn on a stage: the card in hand, what its ghost says, and where the view
/// works.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct EditorDrawing {
    /// The card in hand, as a card names its kind: none in Select mode.
    pub armed: Option<String>,
    /// What the ghost says the next click and drag do, when the pointer is over the stage.
    pub tip: Option<String>,
    /// Why the gesture is refused where the pointer is, when it is.
    pub refused: Option<String>,
    /// What the ghost says to look at in what the gesture lays all the same.
    pub notes: Vec<String>,
    /// The amount the card lays at, in the measure its panel names.
    pub amount: Option<f64>,
    /// Whether the gesture takes away rather than lays.
    pub takes_away: bool,
    /// The rows of the scene tree the gesture would take away.
    pub takes: Vec<String>,
    /// The liquid the gesture would pour.
    pub water: Option<EditorGhostWater>,
    /// The box round what the ghost shows.
    #[schemars(with = "Option<RectSchema>")]
    pub ghost: Option<Rect<WindowPx>>,
    /// The storey worked on.
    pub storey: u8,
    /// The row of the building the view is inside of.
    pub inside: Option<String>,
}

/// The liquid a ghost would pour: the level it would stand at, and how deep it would be at its
/// deepest.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug)]
pub struct EditorGhostWater {
    pub level: Meters,
    pub depth: Meters,
}

/// A pin on a stage: what it stands for, such as a place's name or a way in.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStagePin {
    pub name: String,
    #[schemars(with = "PosSchema")]
    pub at: Pos<WindowPx>,
}

/// Something pressed on the strip over a stage: what it reads, and whether it is on.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStripControl {
    pub name: String,
    pub on: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}
/// The catalogue under a stage: its shelves, the cards it shows and the hotbar.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorCatalogue {
    /// The shelf picked, by its name.
    pub shelf: String,
    pub shelves: Vec<EditorShelf>,
    /// Where what is searched for across every shelf is typed.
    #[schemars(with = "RectSchema")]
    pub search: Rect<WindowPx>,
    /// The cards in sight, in reading order: those scrolled out of sight are not told.
    pub cards: Vec<EditorCard>,
    /// The hotbar's slots that hold a kind.
    pub hotbar: Vec<EditorHotbarSlot>,
    /// What the shelf's list narrows its cards to, where the shelf has one.
    pub narrowing: Option<EditorNarrowing>,
    /// The button that browses every card over the stage, and whether it does.
    pub browse_all: Option<EditorStripControl>,
    /// Where the button stands that keeps the card in hand in its slot.
    #[schemars(with = "Option<RectSchema>")]
    pub keep: Option<Rect<WindowPx>>,
}

/// The list at the end of a shelf's tabs: what it is set to, and where it is pressed.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorNarrowing {
    pub choice: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorShelf {
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A card of the catalogue. Its kind is the path of its file in the game folder, or the name
/// of a card that has no file: a ready-made one, or a group of an area.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorCard {
    pub kind: String,
    /// The name the card shows.
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub armed: bool,
    /// Why the kind can't be armed, when its file doesn't load.
    pub refused: Option<String>,
}

/// A slot of the hotbar: the digit that arms it, and the kind it holds, as a card names it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorHotbarSlot {
    pub digit: u8,
    pub kind: String,
    /// Whether the slot keeps its card, whatever is picked up after it.
    pub kept: bool,
    pub armed: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

impl EditorStage {
    /// Where a point `height` above the ground at `at` shows in the window.
    pub fn window_point(&self, at: Pos<Meters>, height: Meters) -> Pos<WindowPx> {
        let told = Vec3::new(
            (at.x - self.origin.x) as f32,
            height.0 as f32,
            (at.y - self.origin.y) as f32,
        );
        let clip = self.view_proj * told.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        self.viewport.origin
            + Offset::new(
                (ndc.x + 1.0) / 2.0 * self.viewport.size.width,
                (1.0 - ndc.y) / 2.0 * self.viewport.size.height,
            )
    }
}

/// Something the stage holds, by its row of the scene tree, where its middle shows in the window.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStageMark {
    pub row: String,
    #[schemars(with = "PosSchema")]
    pub at: Pos<WindowPx>,
}

/// The preview of a thing on its page.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPreview {
    #[schemars(with = "RectSchema")]
    pub viewport: Rect<WindowPx>,
    /// The clip it plays, by its name.
    pub plays: Option<String>,
    /// The handles over it that can be dragged.
    pub handles: Vec<EditorHandle>,
    /// Where each piece of the model in sight can be clicked, while a click on one changes whether
    /// it glows.
    #[schemars(with = "Vec<PosSchema>")]
    pub pieces: Vec<Pos<WindowPx>>,
    /// What runs in it, where someone walks or wades in it or time passes over it.
    pub run: Option<EditorPreviewRun>,
}

/// What runs in a preview: what it shows in words, whether it runs, the button that starts and
/// stops it, and the ways of showing it that are picked beside it, such as how a terrain lies.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPreviewRun {
    pub said: String,
    pub running: bool,
    #[schemars(with = "RectSchema")]
    pub button: Rect<WindowPx>,
    pub ways: Vec<EditorPreviewWay>,
}

/// One way a preview can be shown.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPreviewWay {
    pub name: String,
    pub picked: bool,
    /// Why it can't be picked, when it can't.
    pub refused: Option<String>,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A handle over a preview or a stage that can be picked and dragged.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorHandle {
    /// What it moves, such as the name of a hand or of an effect.
    pub moves: String,
    pub picked: bool,
    #[schemars(with = "PosSchema")]
    pub at: Pos<WindowPx>,
}

/// The button that opens a model of a thing in another program, and the files its arrow lists.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorModelFiles {
    #[schemars(with = "RectSchema")]
    pub button: Rect<WindowPx>,
    #[schemars(with = "Option<RectSchema>")]
    pub arrow: Option<Rect<WindowPx>>,
    /// Every model file of the thing, the one the button opens first.
    pub files: Vec<String>,
    /// The files as the open list shows them, while it is open.
    pub listed: Vec<EditorModelFile>,
}

/// A model file in a list, picked where it is.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorModelFile {
    pub file: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// What a page says of a model another program saved.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorModelCard {
    pub model: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub says: EditorModelSaid,
    /// What answers the card as a whole, in reading order.
    #[schemars(with = "Vec<RectSchema>")]
    pub buttons: Vec<Rect<WindowPx>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(rename_all = "snake_case")]
pub enum EditorModelSaid {
    /// It was taken in: what of it differs from the version before.
    Changed(Vec<EditorModelChange>),
    /// It can't be taken in, for this reason.
    Refused(String),
    /// No version of it is known to compare it with.
    Unknown,
}

/// A line of what changed in a model.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorModelChange {
    pub says: String,
    pub detail: String,
    pub chosen: EditorModelChoice,
    pub choices: Vec<EditorModelChoiceShown>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorModelChoice {
    AsItWas,
    New,
    NewAtItsOldLength,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorModelChoiceShown {
    pub choice: EditorModelChoice,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// What a model just brought in becomes, line by line, each proposed from the model.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorImportSheet {
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub lines: Vec<EditorSheetLine>,
    #[schemars(with = "RectSchema")]
    pub create: Rect<WindowPx>,
    #[schemars(with = "RectSchema")]
    pub cancel: Rect<WindowPx>,
}

/// The buttons that copy a look and paste one.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorLookPaste {
    #[schemars(with = "RectSchema")]
    pub copy: Rect<WindowPx>,
    #[schemars(with = "RectSchema")]
    pub paste: Rect<WindowPx>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorDropGroup {
    pub group: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A line of an import sheet, answered where it is.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSheetLine {
    pub label: String,
    pub value: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A clip laid out over its time.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStrip {
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub clip: String,
    pub lasts: Millis,
    pub playing: bool,
    pub playhead: EditorMoment,
    pub marks: Vec<EditorStripMark>,
}

/// A moment of a strip, and where it shows.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorMoment {
    pub time: Millis,
    #[schemars(with = "PosSchema")]
    pub at: Pos<WindowPx>,
}

/// A moment marked on a strip, by the word its row of the table says.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStripMark {
    pub kind: String,
    pub picked: bool,
    #[serde(flatten)]
    pub moment: EditorMoment,
}

/// How the scenery of the views stands.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorScenery {
    /// No view draws an area.
    None,
    /// What a view takes in is still being stood or readied.
    Standing,
    /// Every view's scenery stands whole.
    Stood,
}

/// The trees the editor drew in a frame, each with the rows it showed.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct EditorTrees {
    pub trees: Vec<EditorTree>,
}

/// A tree as drawn: a list of the game's things, named after the kind it holds with its groups as
/// folders, or an area's scene.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTree {
    pub name: String,
    /// Where the tree shows its rows, scrolled.
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// The rows it drew, top to bottom, those scrolled out of the tree's rect included.
    pub rows: Vec<EditorTreeRow>,
    pub selected: Vec<String>,
    /// The row the keys are on, while they go to the tree.
    pub cursor: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTreeRow {
    pub id: String,
    /// The name it shows.
    pub name: String,
    /// The signs it bears, each by the word it stands for, such as `hidden` or `clock`.
    pub marks: Vec<String>,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub folder: bool,
    pub open: bool,
    /// How many things a group shows, or a row that folds alike neighbours into one.
    pub count: Option<usize>,
    /// What it says at its end, such as the times of day what it stands for is there: empty
    /// where it says nothing.
    pub detail: String,
    /// Whether what it stands for is hidden on the stage.
    pub hidden: bool,
}

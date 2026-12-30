//! What a pass of the interface drew, for the frame log and the probe: the regions the window is
//! parted into with what the frame round the page says, the trees with the rows they showed, the stage with what it holds where it shows,
//! and how long the trees and the stage's overlays took to draw. Kept in egui's data for the pass, begun anew before each.

use std::time::Duration;

use bevy::math::Mat4;
use engine::core::content::DefaultUse;
use engine::core::math::Pos;
use engine::core::units::{Meters, Millis};
use engine::systems::probe::EditorRegion;
use ui::egui::emath::TSTransform;
use ui::egui::{self, Context, Id, Pos2, Rect, Ui};
use ui::list_row::RowMarks;
use ui::timeline::{RunHolds, RunRow, RunShown, TimelineHolds, TimelineRow, TimelineShown};

use crate::forms::Standing;
use crate::import::repair::PartChoice;
use crate::landing::PagePlace;
use crate::views::area::camera::OrbitCamera;

#[derive(Clone, Default)]
pub struct ShownPass {
    /// Whether a probe asked for a snapshot of the pass, so it reports what only a probe reads.
    pub probed: bool,
    /// The spots of the ground a probe asked the stage to place in the window.
    pub asked_spots: Vec<Pos<Meters>>,
    pub regions: Vec<(EditorRegion, Rect)>,
    pub sections: Vec<ShownSection>,
    pub tabs: Vec<ShownTab>,
    pub thing: Option<ShownThing>,
    pub several: Option<ShownSeveral>,
    pub table: Option<ShownTable>,
    pub skill_tree: Option<ShownSkillTree>,
    pub picker: Option<ShownPicker>,
    pub list_head: Option<ShownListHead>,
    pub line: Option<ShownLine>,
    pub naming: Option<ShownNaming>,
    /// Whether the page in front says that its thing has problems.
    pub has_problems: bool,
    pub problems: Vec<ShownProblem>,
    pub search: Option<ShownSearch>,
    pub search_box: Option<ShownSearchBox>,
    /// What a view drew over its stage that takes the pointer from it.
    pub covers: Vec<Rect>,
    pub trees: Vec<ShownTree>,
    pub stage: Option<ShownStage>,
    pub catalogue: Option<ShownCatalogue>,
    pub stage_strip: Option<ShownStageStrip>,
    pub timelines: Vec<ShownTimeline>,
    pub spells: Option<ShownSpells>,
    pub preview: Option<ShownPreview>,
    pub strip: Option<ShownStrip>,
    pub edited_elsewhere: Option<ShownModels>,
    pub model_cards: Vec<ShownModelCard>,
    pub import_sheet: Option<ShownImportSheet>,
    pub look_paste: Option<ShownLookPaste>,
    /// The names a paste asks about, while it does.
    pub paste_asked: Option<Vec<ShownPastedName>>,
    /// The groups of pieces a dragged piece can be let go on, by name.
    pub drop_groups: Vec<(String, Rect)>,
    pub formulas: Vec<ShownFormula>,
    pub talk_lines: Vec<ShownTalkLine>,
    pub player: Option<ShownPlayer>,
    pub tree_time: Duration,
    pub overlay_time: Duration,
}

/// The row of a weather's spells, with the arrows from the chosen one.
#[derive(Clone)]
pub struct ShownSpells {
    pub pointer: String,
    pub rect: Rect,
    pub spells: Vec<ShownSpell>,
    pub arrows: Vec<ShownSpellArrow>,
    /// The button that adds a spell.
    pub add: Rect,
    /// Whether the row has the keys.
    pub focused: bool,
}

#[derive(Clone)]
pub struct ShownSpell {
    pub name: String,
    pub rect: Rect,
    pub chosen: bool,
    pub remove: Option<Rect>,
}

/// An arrow from the chosen spell to one that may follow it, by that one's place, and where its
/// share and percent are written.
#[derive(Clone)]
pub struct ShownSpellArrow {
    pub to: usize,
    pub share: f32,
    pub percent: f32,
    pub rect: Rect,
}

/// A strip of time with its bars or keys, and what of the thing's file each is.
#[derive(Clone)]
pub struct ShownTimeline {
    pub pointer: String,
    pub lasts: f32,
    pub playhead: f32,
    pub rect: Rect,
    pub playhead_rect: Rect,
    pub rows: Vec<ShownTimelineRow>,
}

#[derive(Clone)]
pub struct ShownTimelineRow {
    pub pointer: String,
    pub name: String,
    pub open: bool,
    pub seen: bool,
    pub rect: Rect,
    pub eye: Option<Rect>,
    /// When its bar starts and ends, and where it is drawn.
    pub bar: Option<(f32, f32, Rect)>,
    pub keys: Vec<(f32, Rect)>,
    /// The stretches of a row that holds several, each with when it starts and ends and what it
    /// says.
    pub spans: Vec<(f32, f32, String, Rect)>,
}

#[derive(Clone)]
pub struct ShownSection {
    pub title: &'static str,
    pub entries: Vec<ShownMenuEntry>,
}

#[derive(Clone)]
pub struct ShownMenuEntry {
    pub title: &'static str,
    pub count: Option<usize>,
    pub lit: bool,
    pub rect: Rect,
}

#[derive(Clone)]
pub struct ShownTab {
    pub title: String,
    pub file: Option<String>,
    pub front: bool,
    pub rect: Rect,
}

/// The page of a thing, for a probe.
#[derive(Clone, Default)]
pub struct ShownThing {
    pub path: String,
    pub kind: String,
    pub name: String,
    pub based_on: Option<ShownBasedOn>,
    pub bases: Vec<String>,
    pub inherits: Option<String>,
    pub add: Option<Rect>,
    /// The headings and where each is pressed: none where the page has no room for them.
    pub legend: Vec<(String, bool, Rect)>,
    pub fields: Vec<ShownField>,
    pub lists: Vec<ShownList>,
    /// For the page of what every thing of a kind starts from, how many there are.
    pub starts: Option<usize>,
    pub tries: Option<ShownTry>,
    pub scripts: Vec<ShownScript>,
}

/// The button that tries a thing in the game.
#[derive(Clone)]
pub struct ShownTry {
    pub rect: Rect,
    /// Why it can't be tried, when it can't.
    pub refused: Option<String>,
}

#[derive(Clone)]
pub struct ShownBasedOn {
    pub path: Option<String>,
    pub text: String,
    pub rect: Rect,
    pub off: Option<Rect>,
}

#[derive(Clone)]
pub struct ShownField {
    pub pointer: String,
    pub label: String,
    pub rect: Rect,
    pub stands: Standing,
    /// The value as its box or its card says it.
    pub value: Option<String>,
    /// How many things take it from here, on the page of what every thing of a kind starts from.
    pub uses: Option<DefaultUse>,
    pub refused: Option<String>,
    pub mark: Option<Rect>,
    /// The button that adds it to all, or takes the value offered.
    pub offer: Option<Rect>,
}

/// A list of values on a page, with its rows and the button that adds one.
#[derive(Clone)]
pub struct ShownList {
    pub pointer: String,
    pub heading: String,
    pub rows: Vec<ShownListRow>,
    pub add: Option<Rect>,
}

#[derive(Clone)]
pub struct ShownListRow {
    pub pointer: String,
    /// What it holds, in a sentence.
    pub said: String,
    pub rect: Rect,
    /// Whether its card is open, for a row that is one.
    pub open: Option<bool>,
    /// Whether it is the row at hand, which the keys act on.
    pub marked: bool,
    pub marks: RowMarks,
}

impl ShownField {
    fn on_canvas(&mut self, canvas: TSTransform) {
        let own = std::iter::once(&mut self.rect);
        let marks = own.chain(&mut self.mark).chain(&mut self.offer);
        marks.for_each(|rect| *rect = canvas * *rect);
    }
}

impl ShownList {
    fn on_canvas(&mut self, canvas: TSTransform) {
        let rows = self.rows.iter_mut().flat_map(|row| {
            let RowMarks { grip, copy, remove } = &mut row.marks;
            let marks = grip.iter_mut().chain(copy).chain(remove);
            std::iter::once(&mut row.rect).chain(marks)
        });
        rows.chain(&mut self.add)
            .for_each(|rect| *rect = canvas * *rect);
    }
}

/// The script of the thing on the page, as its diagram shows it.
#[derive(Clone)]
pub struct ShownScript {
    pub pointer: String,
    /// The frame its diagram is drawn in.
    pub rect: Rect,
    /// Whether it has the whole window but for the preview.
    pub whole: bool,
    pub nodes: Vec<ShownScriptNode>,
    pub wires: Vec<ShownScriptWire>,
    /// Where each bend of the picked wire is taken hold of.
    pub bends: Vec<Pos2>,
}

#[derive(Clone)]
pub struct ShownScriptNode {
    pub pointer: String,
    /// The word files write it with.
    pub word: String,
    /// What it is, at its head.
    pub kind: String,
    /// What its designer calls it.
    pub name: Option<String>,
    /// What it does, in a sentence.
    pub said: String,
    /// The values it reads, where the wires that bring each arrive.
    pub reads: Vec<ShownScriptValue>,
    /// The values it hands on, by the dots of them that show.
    pub hands: Vec<ShownScriptValue>,
    /// The dots that show.
    pub dots: Vec<ShownScriptDot>,
    pub picked: bool,
    /// Whether a play of the page is at it.
    pub running: bool,
    pub refused: Option<String>,
    /// What it is moved by.
    pub grip: Rect,
    pub rect: Rect,
}

/// A value of a node, by its name there.
#[derive(Clone)]
pub struct ShownScriptValue {
    pub name: String,
    pub at: Pos2,
}

/// A way a node goes on by.
#[derive(Clone)]
pub struct ShownScriptDot {
    /// Where the node says where it leads, as a pointer from the node.
    pub way: String,
    pub said: String,
    /// Where the node it leads to stands in the file: none where the script ends there.
    pub to: Option<String>,
    pub at: Pos2,
}

#[derive(Clone)]
pub struct ShownScriptWire {
    /// The node it leaves, the way it leaves that by or the value it brings from there, and the node
    /// it leads to.
    pub from: String,
    pub way: String,
    pub to: String,
    /// The name the node it leads to reads what it brings by: none for one the script goes on by.
    pub read_as: Option<String>,
    /// Whether it leads back to where the script has been.
    pub back: bool,
    /// Whether a play of the page has come by it.
    pub walked: bool,
    pub points: Vec<Pos2>,
}

/// A box an expression is typed in.
#[derive(Clone)]
pub struct ShownFormula {
    pub pointer: String,
    pub text: String,
    pub rect: Rect,
    /// What explains it under the pointer: the mark beside it, or the box where it has none.
    pub help: Rect,
    /// What it offers to go on with, while it is typed in.
    pub offers: Vec<String>,
    /// What it comes to: at each rank on a skill's page, and elsewhere where it names nothing of
    /// the game.
    pub result: Option<String>,
    /// The stretch that doesn't read, by its bytes, and why.
    pub wrong: Option<(usize, usize, String)>,
    pub typing: bool,
}

/// A line of a talk as its box shows it, tags and all.
#[derive(Clone)]
pub struct ShownTalkLine {
    pub pointer: String,
    pub text: String,
    /// Where the mark of each pause in it stands.
    pub pauses: Vec<Rect>,
}

/// The play of what the thing on the page does.
#[derive(Clone, Default)]
pub struct ShownPlayer {
    pub buttons: Vec<ShownPlayerButton>,
    /// The node it is at.
    pub at: Option<String>,
    pub conversation: Option<ShownConversation>,
}

/// A button of the play, where it stands whether it shows or not.
#[derive(Clone)]
pub struct ShownPlayerButton {
    pub label: &'static str,
    pub rect: Rect,
    pub shows: bool,
}

/// The conversation a play of the page is in.
#[derive(Clone)]
pub struct ShownConversation {
    pub speaker: String,
    pub line: String,
    /// Whether the line still types out.
    pub typing: bool,
    pub answers: Vec<String>,
    pub has_keys: bool,
}

/// The page of several things: what stands at its head.
#[derive(Clone)]
pub struct ShownSeveral {
    pub kind: Option<String>,
    pub files: Vec<String>,
    pub delete: Rect,
    pub duplicate: Rect,
    /// What pastes the look copied last on all of them, where they are such as have one.
    pub paste_look: Option<Rect>,
}

/// The list to choose from that a box of a page opened.
#[derive(Clone)]
pub struct ShownPicker {
    /// The value it is for, as a pointer into the thing's file.
    pub pointer: String,
    pub rect: Rect,
    pub search: Rect,
    pub typed: String,
    /// The line that makes a new thing or takes a file, where there is one.
    pub new: Option<ShownPickerRow>,
    pub groups: Vec<(String, usize)>,
    /// The rows in sight.
    pub rows: Vec<ShownPickerRow>,
}

#[derive(Clone)]
pub struct ShownPickerRow {
    pub group: Option<String>,
    pub name: String,
    /// What tells it from the others of its name.
    pub apart: Option<String>,
    pub file: Option<String>,
    pub lit: bool,
    pub rect: Rect,
}

/// The head of the open list: its filter and its buttons, each where it stands.
#[derive(Clone)]
pub struct ShownListHead {
    pub filter: Rect,
    pub table: Option<Rect>,
    pub new: Option<Rect>,
    /// What narrows the list at a press: its name, whether it does, and where it stands.
    pub chips: Vec<(&'static str, bool, Rect)>,
}

/// The message on the line, its buttons ending with the cross that closes it.
#[derive(Clone)]
pub struct ShownLine {
    pub text: String,
    pub buttons: Vec<(&'static str, Rect)>,
    pub waiting: usize,
    /// The places unfolded under it.
    pub places: Vec<ShownPlaceLeft>,
}

/// A thing the line tells of, and what is wrong with it.
#[derive(Clone)]
pub struct ShownPlaceLeft {
    pub file: String,
    pub name: String,
    pub said: String,
    pub rect: Rect,
}

/// The name being typed on the page in front.
#[derive(Clone)]
pub struct ShownNaming {
    pub name: String,
    pub problem: Option<String>,
    pub rect: Rect,
}

/// A line of the problems page.
#[derive(Clone)]
pub struct ShownProblem {
    pub thing: String,
    pub name: String,
    pub fields: Vec<String>,
    pub sentence: String,
    pub warning: bool,
    pub rect: Rect,
    pub button: Option<(&'static str, Rect)>,
}

/// The box what is searched for is typed in, and whether its answers show.
#[derive(Clone)]
pub struct ShownSearchBox {
    pub rect: Rect,
    pub text: String,
    pub open: bool,
}

#[derive(Clone, Default)]
pub struct ShownSearch {
    /// The text these answer, the one typed before while the answers to what is typed now are worked out.
    pub text: String,
    pub groups: Vec<ShownAnswerGroup>,
    pub answers: Vec<ShownAnswer>,
}

#[derive(Clone)]
pub struct ShownAnswerGroup {
    pub title: &'static str,
    pub count: usize,
}

#[derive(Clone)]
pub struct ShownAnswer {
    pub group: &'static str,
    pub name: String,
    pub said: Option<String>,
    pub detail: String,
    pub kind: Option<String>,
    pub place: Option<PagePlace>,
    pub lit: bool,
    pub rect: Rect,
}

#[derive(Clone)]
pub struct ShownTree {
    pub name: &'static str,
    pub rect: Rect,
    pub rows: Vec<ShownRow>,
    pub selected: Vec<String>,
    /// The row the keys are on, while they go to the tree.
    pub cursor: Option<String>,
}

#[derive(Clone)]
pub struct ShownRow {
    pub id: String,
    pub name: String,
    /// How many things a group shows.
    pub count: Option<usize>,
    /// What the row says at its end.
    pub detail: String,
    /// The signs the row bears, by the word each stands for, where a probe asked.
    pub marks: Vec<&'static str>,
    pub rect: Rect,
    pub folder: bool,
    pub open: bool,
    /// Whether what it stands for is hidden on the stage.
    pub hidden: bool,
}

#[derive(Clone)]
pub struct ShownStage {
    pub rect: Rect,
    pub view_proj: Mat4,
    pub camera: OrbitCamera,
    pub farthest: Meters,
    /// What the stage holds nearest the middle of its rect, each by its scene row, where it shows.
    pub marks: Vec<(String, Pos2)>,
    /// The scene row a click at the pointer picks.
    pub picked: Option<String>,
    /// The ground under the pointer.
    pub pointer: Option<Pos<Meters>>,
    /// Where each spot a probe asked about shows: none for one out of the stage's rect.
    pub spots: Vec<Option<Pos2>>,
    pub drawing: ShownDrawing,
    /// The handles of what is selected, by what each changes.
    pub handles: Vec<ShownHandle>,
    /// The pins standing on the stage, by what each stands for.
    pub pins: Vec<(String, Pos2)>,
    /// What *Show* paints over the picture.
    pub ticks: Vec<&'static str>,
    /// The hour the picture is seen at, where it is looked at away from the day's own.
    pub hour: Option<f32>,
    /// The spell of weather the picture is seen in.
    pub spell: Option<String>,
    /// How many things of the scene are hidden.
    pub hidden: usize,
    /// The line under the stage, as it reads.
    pub readout: String,
}

/// What is being drawn on the stage: the card in hand, what its ghost says and why it is
/// refused, what the gesture would lay or take, and the storey and building worked in.
#[derive(Clone, Default)]
pub struct ShownDrawing {
    pub armed: Option<String>,
    pub tip: Option<String>,
    pub refused: Option<String>,
    /// What is to look at in what the gesture lays all the same.
    pub notes: Vec<String>,
    /// The amount the card lays at.
    pub amount: Option<f64>,
    /// Whether the gesture takes away.
    pub takes_away: bool,
    /// What the gesture would take away, by where each is written in the scene.
    pub takes: Vec<String>,
    /// The level a liquid would stand at, and how deep it would be at its deepest.
    pub water: Option<(Meters, Meters)>,
    /// The box round what the ghost shows.
    pub ghost: Option<Rect>,
    pub storey: u8,
    pub inside: Option<String>,
}

/// The strip over the stage: its controls, and the ticks of *Show* while its list is open.
#[derive(Clone, Default)]
pub struct ShownStageStrip {
    pub controls: Vec<ShownControl>,
    pub ticks: Vec<ShownControl>,
}

/// Something of the strip that is pressed: what it reads, where, and whether it is on.
#[derive(Clone)]
pub struct ShownControl {
    pub name: String,
    pub rect: Rect,
    pub on: bool,
}

#[derive(Clone)]
pub struct ShownCatalogue {
    pub shelf: &'static str,
    pub shelves: Vec<(&'static str, Rect)>,
    pub search: Rect,
    pub cards: Vec<ShownCard>,
    pub hotbar: Vec<ShownSlot>,
    /// What the list at the shelf's right end is narrowed to, and where the list stands.
    pub narrowing: Option<(String, Rect)>,
    /// Whether every card is browsed over the stage, and where the button that says so stands.
    pub browse_all: Option<(bool, Rect)>,
    /// Where *Keep* stands.
    pub keep: Option<Rect>,
    /// What docks the catalogue at each side of the stage, by the side: whether it stands there,
    /// and where the button is.
    pub docks: Vec<(&'static str, bool, Rect)>,
}

#[derive(Clone)]
pub struct ShownCard {
    pub kind: String,
    pub name: String,
    pub rect: Rect,
    pub armed: bool,
    pub refused: Option<String>,
}

#[derive(Clone)]
pub struct ShownSlot {
    pub digit: u8,
    pub kind: String,
    pub kept: bool,
    pub armed: bool,
    pub rect: Rect,
}

/// The preview of a thing on its page: the clip it plays and the handles over it.
#[derive(Clone)]
pub struct ShownPreview {
    pub rect: Rect,
    pub plays: Option<String>,
    pub handles: Vec<ShownHandle>,
    /// The pieces of the model a click changes, where a probe asked.
    pub pieces: Vec<Pos2>,
    /// What runs in it, where someone walks or wades in it or time passes over it.
    pub run: Option<ShownRun>,
}

/// What runs in a preview: what it shows in words, whether it runs, the button that starts and
/// stops it, and the way it is shown, which is picked beside it.
#[derive(Clone)]
pub struct ShownRun {
    pub said: String,
    pub running: bool,
    pub button: Rect,
    pub way: Option<ShownWay>,
}

/// The way a preview is shown, and the box that picks another.
#[derive(Clone, Debug)]
pub struct ShownWay {
    pub name: String,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub struct ShownHandle {
    pub moves: String,
    pub picked: bool,
    pub at: Pos2,
}

/// The button that opens a model of the page's thing in another program, and the files its arrow
/// lists.
#[derive(Clone)]
pub struct ShownModels {
    pub button: Rect,
    pub arrow: Option<Rect>,
    pub files: Vec<String>,
    /// The files as the open list has them, each with where it is picked.
    pub rows: Vec<(String, Rect)>,
}

/// What a page says of a model another program saved.
#[derive(Clone)]
pub struct ShownModelCard {
    pub model: String,
    pub rect: Rect,
    pub state: ShownModelState,
    /// What the card as a whole is answered with, in reading order.
    pub buttons: Vec<Rect>,
}

#[derive(Clone)]
pub enum ShownModelState {
    Changed(Vec<ShownChange>),
    Refused(String),
    Unknown,
}

/// A line of what changed.
#[derive(Clone)]
pub struct ShownChange {
    pub says: String,
    pub detail: String,
    pub chosen: PartChoice,
    /// The box that picks another answer.
    pub choices: Rect,
}

/// The sheet of what a model just brought in becomes.
#[derive(Clone)]
pub struct ShownImportSheet {
    pub rect: Rect,
    /// Each line by its label, with what it says and where it is answered.
    pub lines: Vec<(String, String, Rect)>,
    pub create: Rect,
    pub cancel: Rect,
}

/// Where a look is copied and another pasted.
#[derive(Clone)]
pub struct ShownLookPaste {
    pub copy: Rect,
    pub paste: Rect,
}

/// The strip of the clip a preview plays.
#[derive(Clone)]
pub struct ShownStrip {
    pub rect: Rect,
    pub clip: String,
    pub lasts: Millis,
    pub playing: bool,
    pub playhead: (Millis, Pos2),
    pub marks: Vec<ShownStripMark>,
}

#[derive(Clone)]
pub struct ShownStripMark {
    pub kind: &'static str,
    pub picked: bool,
    pub time: Millis,
    pub at: Pos2,
}

/// Begins a pass, reporting what only a probe reads when `probed`: when a probe asked for it,
/// with the spots of the ground it asked the stage to place.
pub fn begin(ctx: &Context, probed: bool, asked_spots: Vec<Pos<Meters>>) {
    ctx.data_mut(|data| {
        data.insert_temp(
            id(),
            ShownPass {
                probed,
                asked_spots,
                ..ShownPass::default()
            },
        );
    });
}

/// The spots of the ground a probe asked the stage of the pass to place in the window.
pub fn asked_spots(ctx: &Context) -> Vec<Pos<Meters>> {
    with_pass(ctx, |pass| pass.asked_spots.clone())
}

/// What the pass begun last drew.
pub fn pass(ctx: &Context) -> ShownPass {
    with_pass(ctx, |pass| pass.clone())
}

pub fn probed(ctx: &Context) -> bool {
    with_pass(ctx, |pass| pass.probed)
}

pub fn region(ctx: &Context, region: EditorRegion, rect: Rect) {
    with_pass(ctx, |pass| pass.regions.push((region, rect)));
}

/// The region of the window that what has the keyboard stands in.
pub fn keyboard_region(ctx: &Context) -> Option<EditorRegion> {
    let focused = ui::keys::focused(ctx)?;
    // A menu stands over the regions, in none of them.
    if focused.layer_id.order > egui::Order::Middle {
        return None;
    }
    let at = focused.rect;
    let regions = pass(ctx).regions;
    // A region that has the keys itself may have the middle of it in one that stands within it.
    let itself = regions.iter().find(|(_, rect)| *rect == at);
    let holding = || {
        let mut innermost = regions.iter().rev();
        innermost.find(|(_, rect)| rect.contains(at.center()))
    };
    itself.or_else(holding).map(|(region, _)| *region)
}

pub fn sections(ctx: &Context, sections: Vec<ShownSection>) {
    with_pass(ctx, |pass| pass.sections = sections);
}

pub fn tabs(ctx: &Context, tabs: Vec<ShownTab>) {
    with_pass(ctx, |pass| pass.tabs = tabs);
}

/// Tells the pass of the page of a thing it draws, where a probe asked for it.
pub fn thing(ctx: &Context, change: impl FnOnce(&mut ShownThing)) {
    if probed(ctx) {
        with_pass(ctx, |pass| change(pass.thing.get_or_insert_default()));
    }
}

pub fn several(ctx: &Context, several: ShownSeveral) {
    with_pass(ctx, |pass| pass.several = Some(several));
}

pub fn picker(ctx: &Context, picker: ShownPicker) {
    with_pass(ctx, |pass| pass.picker = Some(picker));
}

/// Tells the pass of the head of the open list, a part of it at a time.
pub fn list_head(ctx: &Context, change: impl FnOnce(&mut ShownListHead)) {
    with_pass(ctx, |pass| {
        change(pass.list_head.get_or_insert(ShownListHead {
            filter: Rect::NOTHING,
            table: None,
            new: None,
            chips: Vec::new(),
        }));
    });
}

pub fn field(ctx: &Context, field: ShownField) {
    thing(ctx, |thing| thing.fields.push(field));
}

pub fn list(ctx: &Context, list: ShownList) {
    thing(ctx, |thing| thing.lists.push(list));
}

pub fn script(ctx: &Context, script: impl FnOnce() -> ShownScript) {
    thing(ctx, |thing| thing.scripts.push(script()));
}

/// Draws with `add` what stands on a canvas that is moved and zoomed: what it tells of itself stands
/// where the window shows it.
pub fn on_canvas<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let told = |ctx: &Context| {
        with_pass(ctx, |pass| {
            let thing = pass.thing.as_ref();
            let fields = thing.map_or((0, 0), |thing| (thing.fields.len(), thing.lists.len()));
            (fields, pass.formulas.len(), pass.talk_lines.len())
        })
    };
    let ((fields, lists), formulas, lines) = told(ui.ctx());
    let made = add(ui);
    let Some(canvas) = ui.ctx().layer_transform_to_global(ui.layer_id()) else {
        return made;
    };
    with_pass(ui.ctx(), |pass| {
        if let Some(thing) = &mut pass.thing {
            thing.fields[fields..]
                .iter_mut()
                .for_each(|field| field.on_canvas(canvas));
            thing.lists[lists..]
                .iter_mut()
                .for_each(|list| list.on_canvas(canvas));
        }
        for formula in &mut pass.formulas[formulas..] {
            formula.rect = canvas * formula.rect;
            formula.help = canvas * formula.help;
        }
        for line in &mut pass.talk_lines[lines..] {
            line.pauses
                .iter_mut()
                .for_each(|pause| *pause = canvas * *pause);
        }
    });
    made
}

pub fn formula(ctx: &Context, formula: ShownFormula) {
    with_pass(ctx, |pass| pass.formulas.push(formula));
}

pub fn talk_line(ctx: &Context, line: ShownTalkLine) {
    with_pass(ctx, |pass| pass.talk_lines.push(line));
}

/// Tells the pass of the play of the page it draws, where a probe asked for it.
pub fn player(ctx: &Context, change: impl FnOnce(&mut ShownPlayer)) {
    if probed(ctx) {
        with_pass(ctx, |pass| change(pass.player.get_or_insert_default()));
    }
}

pub fn line(ctx: &Context, line: ShownLine) {
    with_pass(ctx, |pass| pass.line = Some(line));
}

pub fn naming(ctx: &Context, naming: ShownNaming) {
    with_pass(ctx, |pass| pass.naming = Some(naming));
}

pub fn has_problems(ctx: &Context) {
    with_pass(ctx, |pass| pass.has_problems = true);
}

pub fn problem(ctx: &Context, problem: ShownProblem) {
    with_pass(ctx, |pass| pass.problems.push(problem));
}

pub fn search(ctx: &Context, search: ShownSearch) {
    with_pass(ctx, |pass| pass.search = Some(search));
}

pub fn search_box(ctx: &Context, search_box: ShownSearchBox) {
    with_pass(ctx, |pass| pass.search_box = Some(search_box));
}

/// Tells of the timeline of what stands at `pointer`, `lasts` seconds long, each of its rows at
/// what `row_at` says of its index.
pub fn timeline(
    ctx: &Context,
    pointer: &str,
    (lasts, playhead): (f32, f32),
    (rows, drawn): (&[TimelineRow], &TimelineShown),
    row_at: impl Fn(usize) -> String,
) {
    if !probed(ctx) {
        return;
    }
    let rows = rows.iter().zip(&drawn.rows).enumerate();
    let timeline = ShownTimeline {
        pointer: pointer.to_owned(),
        lasts,
        playhead,
        rect: drawn.rect,
        playhead_rect: drawn.playhead,
        rows: rows
            .map(|(index, (row, drawn))| ShownTimelineRow {
                pointer: row_at(index),
                name: row.name.to_owned(),
                open: row.open,
                seen: row.seen.unwrap_or(true),
                rect: drawn.name,
                eye: drawn.eye,
                bar: match row.holds {
                    TimelineHolds::Bar { from, to, .. } => drawn.bar.map(|rect| (from, to, rect)),
                    TimelineHolds::Keys(_) => None,
                },
                keys: match row.holds {
                    TimelineHolds::Keys(keys) => {
                        let moments = keys.iter().map(|(at, _)| *at);
                        moments.zip(drawn.keys.iter().copied()).collect()
                    }
                    TimelineHolds::Bar { .. } => Vec::new(),
                },
                spans: Vec::new(),
            })
            .collect(),
    };
    with_pass(ctx, |pass| pass.timelines.push(timeline));
}

/// Tells of a strip of time that only shows what runs: one possible run of what stands at
/// `pointer`, `lasts` seconds long.
pub fn run(
    ctx: &Context,
    pointer: &str,
    (lasts, playhead): (f32, f32),
    (rows, drawn): (&[RunRow], &RunShown),
) {
    if !probed(ctx) {
        return;
    }
    let rows = rows.iter().zip(&drawn.rows);
    let timeline = ShownTimeline {
        pointer: pointer.to_owned(),
        lasts,
        playhead,
        rect: drawn.rect,
        playhead_rect: drawn.playhead,
        rows: rows
            .map(|(row, drawn)| ShownTimelineRow {
                pointer: pointer.to_owned(),
                name: row.name.to_owned(),
                open: false,
                seen: true,
                rect: drawn.name,
                eye: None,
                bar: None,
                keys: match &row.holds {
                    RunHolds::Marks(moments) => {
                        let moments = moments.iter().copied();
                        moments.zip(drawn.marks.iter().copied()).collect()
                    }
                    RunHolds::Spans(_) => Vec::new(),
                },
                spans: match &row.holds {
                    RunHolds::Spans(spans) => (spans.iter().zip(&drawn.marks))
                        .map(|(span, rect)| (span.from, span.to, span.said.clone(), *rect))
                        .collect(),
                    RunHolds::Marks(_) => Vec::new(),
                },
            })
            .collect(),
    };
    with_pass(ctx, |pass| pass.timelines.push(timeline));
}

/// Tells of the row of a weather's spells.
pub fn spells(ctx: &Context, spells: ShownSpells) {
    with_pass(ctx, |pass| pass.spells = Some(spells));
}

pub fn cover(ctx: &Context, rect: Rect) {
    with_pass(ctx, |pass| pass.covers.push(rect));
}

pub fn tree(ctx: &Context, tree: ShownTree, took: Duration) {
    with_pass(ctx, |pass| {
        pass.trees.push(tree);
        pass.tree_time += took;
    });
}

pub fn stage(ctx: &Context, stage: ShownStage) {
    with_pass(ctx, |pass| pass.stage = Some(stage));
}

pub fn preview(ctx: &Context, preview: ShownPreview) {
    with_pass(ctx, |pass| pass.preview = Some(preview));
}

/// Tells of more handles of the preview told of before, drawn in a view beside it.
pub fn preview_handles(ctx: &Context, handles: impl IntoIterator<Item = ShownHandle>) {
    with_pass(ctx, |pass| {
        if let Some(preview) = &mut pass.preview {
            preview.handles.extend(handles);
        }
    });
}

pub fn edited_elsewhere(ctx: &Context, models: ShownModels) {
    with_pass(ctx, |pass| pass.edited_elsewhere = Some(models));
}

pub fn import_sheet(ctx: &Context, sheet: ShownImportSheet) {
    with_pass(ctx, |pass| pass.import_sheet = Some(sheet));
}

pub fn drop_group(ctx: &Context, group: &str, rect: Rect) {
    with_pass(ctx, |pass| pass.drop_groups.push((group.to_owned(), rect)));
}

/// A name a paste asks about.
#[derive(Clone)]
pub struct ShownPastedName {
    pub text: String,
    /// What it could be of: a column, or the body that lacks it.
    pub of: String,
    pub answer: Option<ShownPasteAnswer>,
    /// Where it is answered, in reading order: the box that picks another and what leaves it out,
    /// or once it is left out what takes that back.
    pub answers: Vec<Rect>,
}

#[derive(Clone)]
pub enum ShownPasteAnswer {
    /// What stands for it, as it is called.
    Another(String),
    LeftOut,
}

pub fn paste_asked(ctx: &Context, names: Vec<ShownPastedName>) {
    with_pass(ctx, |pass| pass.paste_asked = Some(names));
}

pub fn look_paste(ctx: &Context, buttons: ShownLookPaste) {
    with_pass(ctx, |pass| pass.look_paste = Some(buttons));
}

pub fn model_card(ctx: &Context, card: ShownModelCard) {
    with_pass(ctx, |pass| pass.model_cards.push(card));
}

pub fn strip(ctx: &Context, strip: ShownStrip) {
    with_pass(ctx, |pass| pass.strip = Some(strip));
}

/// Tells the pass of the catalogue it draws, where a probe asked for it.
pub fn catalogue(ctx: &Context, change: impl FnOnce(&mut ShownCatalogue)) {
    if probed(ctx) {
        with_pass(ctx, |pass| {
            change(pass.catalogue.get_or_insert(ShownCatalogue {
                shelf: "",
                shelves: Vec::new(),
                search: Rect::NOTHING,
                cards: Vec::new(),
                hotbar: Vec::new(),
                narrowing: None,
                browse_all: None,
                docks: Vec::new(),
                keep: None,
            }));
        });
    }
}

/// Tells the pass of the strip over the stage, where a probe asked for it.
pub fn stage_strip(ctx: &Context, change: impl FnOnce(&mut ShownStageStrip)) {
    if probed(ctx) {
        with_pass(ctx, |pass| change(pass.stage_strip.get_or_insert_default()));
    }
}

/// Tells the pass of a tick of *Show* in its open list.
pub fn show_tick(ctx: &Context, name: &str, on: bool, rect: Rect) {
    stage_strip(ctx, |strip| {
        strip.ticks.push(ShownControl {
            name: name.to_owned(),
            rect,
            on,
        });
    });
}

pub fn overlays(ctx: &Context, took: Duration) {
    with_pass(ctx, |pass| pass.overlay_time += took);
}

fn with_pass<R>(ctx: &Context, act: impl FnOnce(&mut ShownPass) -> R) -> R {
    ctx.data_mut(|data| act(data.get_temp_mut_or_default::<ShownPass>(id())))
}

fn id() -> Id {
    egui::Id::new("shown pass")
}

/// A class's skill tree: its skills, and where the first cell stands and the one a column on and a
/// row down.
#[derive(Clone)]
pub struct ShownSkillTree {
    pub nodes: Vec<ShownNode>,
    pub cells: [egui::Pos2; 2],
}

#[derive(Clone)]
pub struct ShownNode {
    pub name: String,
    pub cell: [f32; 2],
    /// Where it is drawn, while it is in sight.
    pub rect: Option<Rect>,
    pub picked: bool,
}

pub fn skill_tree(ctx: &Context, nodes: Vec<ShownNode>, first: egui::Pos2, next: egui::Pos2) {
    let cells = [first, next];
    with_pass(ctx, |pass| {
        pass.skill_tree = Some(ShownSkillTree { nodes, cells })
    });
}

/// The table in front: its columns, the rows and cells in sight, and what stands around them.
#[derive(Clone, Default)]
pub struct ShownTable {
    pub kind: String,
    /// How many rows it shows, and how many there are.
    pub rows: usize,
    pub total: usize,
    /// The headings in sight, each by its column's id and what it is called.
    pub columns: Vec<(String, String, Rect)>,
    /// The names in sight, each by its row's path and what it is called.
    pub names: Vec<(String, String, Rect)>,
    pub cells: Vec<ShownCell>,
    pub handle: Option<Rect>,
    pub foot: Option<String>,
    /// Each filter as its chip says it, where it is pressed to change it and to take it off.
    pub filters: Vec<(String, Rect, Rect)>,
    pub add_filter: Option<Rect>,
    pub filter_form: Option<ShownFilterForm>,
    pub columns_button: Option<Rect>,
    pub work_out: Option<Rect>,
    /// The box a formula is typed in.
    pub formula: Option<Rect>,
    /// What makes a new row.
    pub new: Option<Rect>,
}

/// A filter being made or changed.
#[derive(Clone)]
pub struct ShownFilterForm {
    /// What the column it narrows by is called, and the box that picks another.
    pub column: String,
    pub columns: Rect,
    /// The test picked, in words, and the box that picks another.
    pub test: &'static str,
    pub tests: Rect,
    /// The box of what it is held against, where the test takes that.
    pub value: Option<Rect>,
    /// The button that takes it.
    pub take: Rect,
}

#[derive(Clone)]
pub struct ShownCell {
    pub row: String,
    pub column: String,
    pub text: String,
    /// What it would hold once what is typed is taken.
    pub becomes: Option<String>,
    pub inherited: bool,
    pub marked: bool,
    pub rect: Rect,
}

pub fn table(ctx: &Context, change: impl FnOnce(&mut ShownTable)) {
    if probed(ctx) {
        with_pass(ctx, |pass| change(pass.table.get_or_insert_default()));
    }
}

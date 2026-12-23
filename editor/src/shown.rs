//! What a pass of the interface drew, for the frame log and the probe: the regions the window is
//! parted into with what the frame round the page says, the trees with the rows they showed, the stage with what it holds where it shows,
//! and how long the trees and the stage's overlays took to draw. Kept in egui's data for the pass, begun anew before each.

use std::time::Duration;

use bevy::math::Mat4;
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::probe::EditorRegion;
use ui::egui::{self, Context, Id, Pos2, Rect};

use crate::forms::Standing;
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
    pub line: Option<ShownLine>,
    pub naming: Option<ShownNaming>,
    /// What the page in front says its thing needs.
    pub needs: Option<String>,
    pub problems: Vec<ShownProblem>,
    pub search: Option<ShownSearch>,
    /// What a view drew over its stage that takes the pointer from it.
    pub covers: Vec<Rect>,
    pub trees: Vec<ShownTree>,
    pub stage: Option<ShownStage>,
    pub catalogue: Option<ShownCatalogue>,
    pub tree_time: Duration,
    pub overlay_time: Duration,
}

#[derive(Clone)]
pub struct ShownSection {
    pub title: &'static str,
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
    pub legend: Vec<(String, bool, Rect)>,
    pub fields: Vec<ShownField>,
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
    pub refused: Option<String>,
    pub mark: Option<Rect>,
}

/// The message on the line, its buttons ending with the cross that closes it.
#[derive(Clone)]
pub struct ShownLine {
    pub text: String,
    pub alarming: bool,
    pub buttons: Vec<(&'static str, Rect)>,
    pub waiting: usize,
    /// The places unfolded under it.
    pub places: Vec<ShownPlaceLeft>,
}

/// A thing that named what was deleted, and what became of that.
#[derive(Clone)]
pub struct ShownPlaceLeft {
    pub file: String,
    pub name: String,
    pub left: &'static str,
    pub rect: Rect,
}

/// The name being typed on the page in front, and the path a new thing gets by it.
#[derive(Clone)]
pub struct ShownNaming {
    pub name: String,
    pub path: Option<String>,
    pub problem: Option<String>,
    pub rect: Rect,
    pub path_rect: Option<Rect>,
}

/// A line of the problems page.
#[derive(Clone)]
pub struct ShownProblem {
    pub thing: String,
    pub name: String,
    pub fields: Vec<String>,
    pub sentence: String,
    pub stops: bool,
    pub rect: Rect,
    pub button: Option<(&'static str, Rect)>,
}

#[derive(Clone, Default)]
pub struct ShownSearch {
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
    pub kind: Option<&'static str>,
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
}

#[derive(Clone)]
pub struct ShownRow {
    pub id: String,
    pub name: String,
    /// The signs the row bears, by the word each stands for, where a probe asked.
    pub marks: Vec<&'static str>,
    pub rect: Rect,
    pub folder: bool,
    pub open: bool,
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
}

/// What is being drawn on the stage: the kind armed, what its ghost says and why it is
/// refused, the points of the gesture not yet ended, and the storey and building worked in.
#[derive(Clone, Default)]
pub struct ShownDrawing {
    pub armed: Option<String>,
    pub tip: Option<String>,
    pub refused: Option<String>,
    pub points: usize,
    pub storey: u8,
    pub inside: Option<String>,
}

#[derive(Clone)]
pub struct ShownCatalogue {
    pub shelf: &'static str,
    pub shelves: Vec<(&'static str, Rect)>,
    pub search: Rect,
    pub cards: Vec<ShownCard>,
    pub hotbar: Vec<ShownSlot>,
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
    pub pinned: bool,
    pub armed: bool,
    pub rect: Rect,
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
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .map(|pass| pass.asked_spots)
        .unwrap_or_default()
}

/// What the pass begun last drew.
pub fn pass(ctx: &Context) -> ShownPass {
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .unwrap_or_default()
}

pub fn probed(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .is_some_and(|pass| pass.probed)
}

pub fn region(ctx: &Context, region: EditorRegion, rect: Rect) {
    with_pass(ctx, |pass| pass.regions.push((region, rect)));
}

/// The region of the window that what has the keyboard stands in.
pub fn keyboard_region(ctx: &Context) -> Option<EditorRegion> {
    let at = ui::keys::focused(ctx)?.rect;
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

pub fn field(ctx: &Context, field: ShownField) {
    thing(ctx, |thing| thing.fields.push(field));
}

pub fn line(ctx: &Context, line: ShownLine) {
    with_pass(ctx, |pass| pass.line = Some(line));
}

pub fn naming(ctx: &Context, naming: ShownNaming) {
    with_pass(ctx, |pass| pass.naming = Some(naming));
}

pub fn needs(ctx: &Context, needs: String) {
    with_pass(ctx, |pass| pass.needs = Some(needs));
}

pub fn problem(ctx: &Context, problem: ShownProblem) {
    with_pass(ctx, |pass| pass.problems.push(problem));
}

pub fn search(ctx: &Context, search: ShownSearch) {
    with_pass(ctx, |pass| pass.search = Some(search));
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
            }));
        });
    }
}

pub fn overlays(ctx: &Context, took: Duration) {
    with_pass(ctx, |pass| pass.overlay_time += took);
}

fn with_pass(ctx: &Context, change: impl FnOnce(&mut ShownPass)) {
    ctx.data_mut(|data| change(data.get_temp_mut_or_default::<ShownPass>(id())));
}

fn id() -> Id {
    egui::Id::new("shown pass")
}

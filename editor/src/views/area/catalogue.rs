//! The catalogue: the page's own region at a side of the stage. The hotbar of the cards used last,
//! the five shelves with the list that narrows the one picked, the search across all of them, and
//! their cards. A click on a card picks it up; a drag from one lays it where it is dropped.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use engine::core::content::{Content, ContentFile, FolderReader, parent_of, table_of};
use engine::core::work::{OffFrame, Work, WorkStep};
use engine::systems::GameSettings;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaDef, AreaModule, GroupDef, TerrainDef};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::way::WayDef;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};
use ui::egui;
use ui::egui::{Rangef, Rect as ERect, Stroke as EStroke, Ui, Vec2};
use ui::find::Sought;
use ui::glyph::Mark;
use ui::input;
use ui::panel::{Edge, dock_buttons};
use ui::theme;

use super::kinds::{Armed, Narrowing, ReadyCard, Shelf};
use super::{AreaSnapshot, nodes, view_key};
use crate::app::Editor;
use crate::icons::{self, IconTone};
use crate::kept_answer::{Answered, KeptAnswer};
use crate::keymap::EditorKey;
use crate::lists::group_titles;
use crate::names::title_of_file;
use crate::naming;
use crate::pools::PooledWork;
use crate::rows;
use crate::shown::{self, ShownCard, ShownSlot};

/// Which side of the stage the catalogue stands at.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum CatalogueSide {
    #[default]
    Bottom,
    Right,
    Left,
    Top,
}

impl From<CatalogueSide> for Edge {
    fn from(side: CatalogueSide) -> Edge {
        match side {
            CatalogueSide::Bottom => Edge::Bottom,
            CatalogueSide::Right => Edge::Right,
            CatalogueSide::Left => Edge::Left,
            CatalogueSide::Top => Edge::Top,
        }
    }
}

impl From<Edge> for CatalogueSide {
    fn from(edge: Edge) -> CatalogueSide {
        match edge {
            Edge::Bottom => CatalogueSide::Bottom,
            Edge::Right => CatalogueSide::Right,
            Edge::Left => CatalogueSide::Left,
            Edge::Top => CatalogueSide::Top,
        }
    }
}

/// Which side of the stage the catalogue stands at in the open game.
pub fn side(editor: &Editor) -> CatalogueSide {
    editor
        .remembered()
        .map(|game| game.catalogue_side)
        .unwrap_or_default()
}

/// How deep the catalogue stands at `side` at the least: a row of cards under all that is over them,
/// or three cards beside each other.
pub fn least(ui: &Ui, side: CatalogueSide) -> f32 {
    match side {
        CatalogueSide::Bottom | CatalogueSide::Top => {
            let over = ui.data(|data| data.get_temp::<f32>(egui::Id::new(OVER)));
            let over = over.unwrap_or(3.0 * (ROW + ui.spacing().item_spacing.y));
            2.0 * MARGIN + over + OVER_CARDS + CARD.y
        }
        CatalogueSide::Left | CatalogueSide::Right => {
            2.0 * SIDE_MARGIN + 3.0 * CARD.x + 2.0 * GAP + ui.spacing().scroll.allocated_width()
        }
    }
}

/// How high all that stands over the cards was drawn last.
const OVER: &str = "over the cards of the catalogue";

/// The room the catalogue keeps over its first row and under its cards.
pub const MARGIN: f32 = 4.0;
/// The room it keeps beside them.
pub const SIDE_MARGIN: f32 = 8.0;

const CARD: Vec2 = Vec2::new(88.0, 76.0);
const GAP: f32 = 6.0;
const UNDER_NAME: f32 = 12.0;
const ROW: f32 = ui::controls::CONTROL_HEIGHT;
const OVER_CARDS: f32 = 2.0;
/// The room a first word takes over its cards.
const HEADING: f32 = 18.0;

/// How many cards the hotbar holds.
pub const SLOTS: usize = 9;

/// The cards a designer keeps at hand in a game: each slot's card, and whether it is kept at its
/// number. The slots not kept hold the cards used last, most recent first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotbar {
    slots: [Option<Armed>; SLOTS],
    #[serde(alias = "pinned")]
    kept: [bool; SLOTS],
}

impl Hotbar {
    pub fn slot(&self, slot: usize) -> Option<&Armed> {
        self.slots.get(slot)?.as_ref()
    }

    /// Whether the card of `slot` is kept at its number.
    pub fn kept(&self, slot: usize) -> bool {
        self.kept.get(slot).copied().unwrap_or(false)
    }

    /// The slot that holds `card`.
    pub fn slot_of(&self, card: &Armed) -> Option<usize> {
        (self.slots.iter()).position(|held| held.as_ref() == Some(card))
    }

    /// Takes `card` as the one used last: it goes first among the slots not kept, unless a slot
    /// holds it already.
    pub fn used(&mut self, card: Armed) {
        if !card.kept() || self.slot_of(&card).is_some() {
            return;
        }
        let free: Vec<usize> = (0..SLOTS).filter(|slot| !self.kept[*slot]).collect();
        let mut held: Vec<Armed> = free
            .iter()
            .filter_map(|slot| self.slots[*slot].take())
            .collect();
        held.insert(0, card);
        for (slot, card) in free.into_iter().zip(held) {
            self.slots[slot] = Some(card);
        }
    }

    /// Keeps the card of `slot` at its number, or lets it go where it was kept.
    pub fn keep(&mut self, slot: usize) {
        if self.slot(slot).is_some() {
            self.kept[slot] = !self.kept[slot];
        }
    }

    /// Keeps the cards whose files moved, where `moved` tells they went.
    pub fn follow(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        for card in self.slots.iter_mut().flatten() {
            card.follow(moved);
        }
    }
}

/// What the catalogue of a view shows: the shelf picked and what narrows it, what is searched
/// for, whether every card is browsed, the group whose kinds are shown, and its cards and folders
/// as last listed.
#[derive(Default)]
pub struct Catalogue {
    pub shelf: Shelf,
    pub narrowing: Narrowing,
    pub search: String,
    /// Whether the search takes the keyboard on the next frame.
    pub focus_search: bool,
    pub browse_all: bool,
    /// The group whose kinds stand as the row of cards, with what it is called.
    pub opened: Option<(Armed, String)>,
    /// The text whose search was confirmed before its cards were listed: the first of them is
    /// picked up once they are.
    confirmed: Option<String>,
    row: KeptAnswer<CardQuestion, ListedCards>,
    every: KeptAnswer<CardQuestion, ListedCards>,
    folders: KeptAnswer<(u64, Shelf), ShelfFolders>,
}

impl Catalogue {
    /// Keeps to the group and the folder it shows, where `moved` tells they went.
    pub(super) fn follow(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        if let Some((group, _)) = &mut self.opened {
            group.follow(moved);
        }
        if let Narrowing::Folder(folder) = &mut self.narrowing
            && let Some(to) = moved(folder)
        {
            *folder = to;
        }
    }
}

static LISTING: PooledWork = PooledWork::awaited("Listing the cards", WorkStep::Preparing);

/// All that the cards of a place of the catalogue depend on.
#[derive(Clone, PartialEq)]
struct CardQuestion {
    made: u64,
    asked: Asked,
    searched: String,
}

/// The cards asked for, whatever is searched for among them, and those the search finds.
struct ListedCards {
    every: Arc<[Card]>,
    found: Arc<[Card]>,
    /// Which of those found stand together under one first word.
    by_word: Vec<Range<usize>>,
}

/// The folders a shelf narrows to, and how each reads.
#[derive(Default)]
struct ShelfFolders {
    folders: Vec<String>,
    titles: HashMap<String, String>,
}

/// Which cards are asked for.
#[derive(Clone, PartialEq, Eq)]
enum Asked {
    /// Those of a shelf, as its list narrows it.
    Shelf(Shelf, Narrowing),
    /// The kinds of a group.
    KindsIn(Armed),
    /// Those of every shelf, a shelf after another.
    EveryShelf,
    /// Those of every shelf by name, each once.
    ByName,
}

/// What a card bears beside its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardMark {
    Plain,
    /// A saved group, with how many copies of it are laid.
    Saved {
        copies: usize,
    },
    /// A group of an area, with how many things it holds.
    Group {
        things: usize,
    },
}

impl CardMark {
    /// What stands under the card's name.
    fn says(&self) -> Option<String> {
        match self {
            CardMark::Plain => None,
            CardMark::Saved { copies: 1 } => Some("saved · 1 copy".to_owned()),
            CardMark::Saved { copies } => Some(format!("saved · {copies} copies")),
            CardMark::Group { .. } => Some("group".to_owned()),
        }
    }
}

/// A card: what it picks up, what it is called, and why it can't be picked up when its file
/// doesn't load.
#[derive(Clone)]
pub struct Card {
    pub armed: Armed,
    pub name: String,
    pub refused: Option<String>,
    pub mark: CardMark,
    /// The folder its file lies in, which the search looks through with its name.
    folder: String,
}

/// The hotbar of the open game.
pub fn hotbar(editor: &Editor) -> Hotbar {
    editor
        .remembered()
        .map(|game| game.hotbar.clone())
        .unwrap_or_default()
}

/// Keeps `card` on the hotbar as the one used last.
pub fn used(editor: &mut Editor, card: Armed) {
    if card.kept() {
        editor.remember(|game| game.hotbar.used(card));
    }
}

/// Keeps the card of `slot` of the hotbar at its number, or lets it go.
pub fn keep(editor: &mut Editor, slot: usize) {
    editor.remember(|game| game.hotbar.keep(slot));
}

/// Picks `card` up in the view at `view_key`: the gesture in hand is let go of, the drawer of
/// every card closes.
pub fn arm(editor: &mut Editor, view_key: &str, card: Armed) {
    let view = editor.views.area.view_mut(view_key);
    view.let_go();
    view.drawing.arm(card);
    view.catalogue.browse_all = false;
    view.catalogue.confirmed = None;
}

/// Opens the area worked in last, or the one the game starts in, with the thing at `path` in hand.
pub(crate) fn put_in_the_world(editor: &mut Editor, path: &str) {
    let worked_in = editor.views.area.active.clone();
    let worked_in = worked_in.filter(|bundle| table_of(bundle) == Some(AreaDef::TABLE));
    let starts_in = || {
        let project = editor.project.as_ref()?;
        let content = project.content.as_ref()?;
        let start = &content.try_built::<GameSettings>()?.start;
        project.reader().path_of(start.area).map(str::to_owned)
    };
    let Some(area) = worked_in.or_else(starts_in) else {
        editor.warn("There is no area to put it in yet");
        return;
    };
    editor.open_row(AreaDef::TABLE, &area);
    editor.views.area.ensure_view(&area);
    arm(editor, &view_key(&area), Armed::File(path.to_owned()));
}

/// How many of its cards' pictures the catalogue decodes in one frame: each is decoded whole,
/// which takes a picture the size of a terrain's several milliseconds.
const PICTURES_DECODED_PER_FRAME: u32 = 1;

/// What a click in the catalogue asks for.
enum Picked {
    Card(Armed),
    /// A group's card clicked twice: its kinds become the row of cards.
    Open(Armed, String),
    Make(&'static str),
    ImportModel,
}

/// The catalogue: the hotbar, the shelves, the search, and the cards.
pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let armed = editor.views.area.view(view_key).drawing.armed().cloned();
    let over = ui.scope(|ui| {
        let picked = first_row(editor, ui, view_key, snapshot, armed.as_ref());
        (picked, bar(editor, ui, view_key, snapshot))
    });
    let (picked, confirmed) = over.inner;
    let mut picked = picked.map(Picked::Card);
    let tall = over.response.rect.height() + ui.spacing().item_spacing.y;
    if ui.data(|data| data.get_temp(egui::Id::new(OVER))) != Some(tall) {
        ui.data_mut(|data| data.insert_temp(egui::Id::new(OVER), tall));
        ui.ctx()
            .request_discard("the catalogue is as deep as what stands over its cards");
    }
    let work = editor.work.clone();
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    let (asked, searched) = (asked_of(catalogue), searched_in(catalogue));
    let shelf = catalogue.shelf;
    let listed = list(&mut catalogue.row, &work, snapshot, &asked, &searched);
    if confirmed {
        catalogue.confirmed = Some(searched.clone());
    }
    catalogue.confirmed.take_if(|text| *text != searched);
    // The cards of the game as it was before an edit are still those asked for.
    let is_listed =
        (listed.as_ref()).is_some_and(|listed| listed.question.asks_for(&asked, &searched));
    let confirmed = is_listed && catalogue.confirmed.take().is_some();
    let cards = listed.map_or_default(|listed| listed.answer.found.clone());
    let mut decodes = PICTURES_DECODED_PER_FRAME;
    ui.add_space(OVER_CARDS);
    egui::ScrollArea::vertical()
        .id_salt((view_key, "catalogue"))
        .auto_shrink(false)
        .show_viewport(ui, |ui, view| {
            if cards.is_empty() {
                if is_listed {
                    picked = empty_shelf(ui, shelf, &searched).or(picked.take());
                }
                return;
            }
            let grid = CardGrid::across(ui.available_width());
            let origin = ui.max_rect().min;
            let placed = grid.in_view(origin, view.y_range(), 0..cards.len());
            let armed = armed.as_ref();
            let clicked = show_cards(editor, ui, snapshot, &cards, placed, armed, &mut decodes);
            picked = clicked.or(picked.take());
            ui.set_height(grid.height(cards.len()) - GAP);
        });
    if confirmed && let Some(first) = cards.iter().find(|card| card.refused.is_none()) {
        picked = Some(Picked::Card(first.armed.clone()));
    }
    take(editor, view_key, picked);
}

/// Cards beside and under each other, as many in a row as there is room for.
#[derive(Clone, Copy)]
struct CardGrid {
    columns: usize,
}

const STEP: Vec2 = Vec2::new(CARD.x + GAP, CARD.y + GAP);

impl CardGrid {
    fn across(width: f32) -> CardGrid {
        CardGrid {
            columns: (((width + GAP) / STEP.x) as usize).max(1),
        }
    }

    fn height(self, count: usize) -> f32 {
        count.div_ceil(self.columns) as f32 * STEP.y
    }

    /// Those of `cards` in `view`, which is told from `origin`, where the first stands, each with
    /// where it stands.
    fn in_view(
        self,
        origin: egui::Pos2,
        view: Rangef,
        cards: Range<usize>,
    ) -> impl Iterator<Item = (usize, ERect)> {
        let rows = near(view, STEP.y, cards.len().div_ceil(self.columns));
        let cells = rows.start * self.columns..(rows.end * self.columns).min(cards.len());
        cells.map(move |cell| {
            let (row, column) = (cell / self.columns, cell % self.columns);
            let at = origin + Vec2::new(column as f32, row as f32) * STEP;
            (cards.start + cell, ERect::from_min_size(at, CARD))
        })
    }
}

/// Every card by name over the stage from the catalogue's side, with a heading for each first word.
/// Picking a card up closes it.
pub fn browse_all(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    if !editor.views.area.view(view_key).catalogue.browse_all {
        return;
    }
    let armed = editor.views.area.view(view_key).drawing.armed().cloned();
    let work = editor.work.clone();
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    let searched = searched_in(catalogue);
    let every = &mut catalogue.every;
    let listed = list(every, &work, snapshot, &Asked::ByName, &searched);
    let mut decodes = PICTURES_DECODED_PER_FRAME;
    let mut picked = None;
    egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(EStroke::new(1.0, theme::BORDER))
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            egui::ScrollArea::vertical()
                .id_salt((view_key, "browse all"))
                .auto_shrink(false)
                .show_viewport(ui, |ui, view| {
                    let Some(ListedCards { found, by_word, .. }) =
                        listed.as_deref().map(|listed| &listed.answer)
                    else {
                        return;
                    };
                    let origin = ui.max_rect().min;
                    let width = ui.available_width();
                    let grid = CardGrid::across(width);
                    let in_view = view.y_range().expand(STEP.y);
                    let mut top = 0.0;
                    for group in by_word {
                        let under = top + HEADING;
                        let bottom = under + grid.height(group.len());
                        if in_view.intersects(Rangef::new(top, bottom)) {
                            let heading = ERect::from_min_size(
                                origin + Vec2::new(0.0, top),
                                Vec2::new(width, HEADING),
                            );
                            ui.new_child(egui::UiBuilder::new().max_rect(heading))
                                .label(
                                    theme::muted(first_word(&found[group.start].name)).size(11.5),
                                );
                            let seen = Rangef::new(view.min.y - under, view.max.y - under);
                            let under = origin + Vec2::new(0.0, under);
                            let placed = grid.in_view(under, seen, group.clone());
                            let armed = armed.as_ref();
                            let clicked = show_cards(
                                editor,
                                ui,
                                snapshot,
                                found,
                                placed,
                                armed,
                                &mut decodes,
                            );
                            picked = clicked.or(picked.take());
                        }
                        top = bottom;
                    }
                    ui.set_height(top);
                });
        });
    take(editor, view_key, picked);
}

/// The first word of a card's name, which every card is browsed under.
fn first_word(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// Does what a click in the catalogue asked for.
fn take(editor: &mut Editor, view_key: &str, picked: Option<Picked>) {
    match picked {
        Some(Picked::Card(card)) => arm(editor, view_key, card),
        Some(Picked::Open(card, name)) => {
            editor.views.area.view_mut(view_key).catalogue.opened = Some((card, name));
        }
        Some(Picked::Make(table)) => make(editor, view_key, table),
        Some(Picked::ImportModel) => {
            let picked = rfd::FileDialog::new().set_title("Import a model");
            if let Some(sources) = rows::picked_files(picked) {
                crate::drops::bring_in(editor, sources);
            }
        }
        None => {}
    }
}

/// Which of `count` places of `step` along a line lie in `view`, and the one beside them at each
/// end, for the keyboard to go on to.
fn near(view: Rangef, step: f32, count: usize) -> Range<usize> {
    let last = ((view.max / step).ceil() as usize + 1).min(count);
    let first = ((view.min / step).floor() - 1.0) as usize;
    first.min(last)..last
}

/// Those of `cards` that are `placed`, each where it stands: what a click on one asks for.
fn show_cards(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    cards: &[Card],
    placed: impl Iterator<Item = (usize, ERect)>,
    armed: Option<&Armed>,
    decodes: &mut u32,
) -> Option<Picked> {
    let mut picked = None;
    for (index, rect) in placed {
        let card = &cards[index];
        let lit = armed == Some(&card.armed);
        let id = ui.id().with(("card", index));
        let response = ui.interact(rect, id, egui::Sense::click_and_drag());
        let response = show_card(editor, ui, snapshot, card, lit, response, decodes);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if ui.is_rect_visible(rect) {
            shown::catalogue(ui.ctx(), |shown| {
                shown.cards.push(ShownCard {
                    kind: card.armed.key(),
                    name: card.name.clone(),
                    rect: rect.intersect(ui.clip_rect()),
                    armed: lit,
                    refused: card.refused.clone(),
                });
            });
        }
        if card.refused.is_some() {
            continue;
        }
        response.dnd_set_drag_payload(card.armed.clone());
        if response.double_clicked() && card.mark != CardMark::Plain {
            picked = Some(Picked::Open(card.armed.clone(), card.name.clone()));
        } else if response.clicked() {
            picked = Some(Picked::Card(card.armed.clone()));
        }
    }
    picked
}

/// What an empty shelf offers: a new file of each kind it holds,
/// and a model brought in where it holds things.
fn empty_shelf(ui: &mut Ui, shelf: Shelf, searched: &str) -> Option<Picked> {
    let mut picked = None;
    if !searched.is_empty() {
        ui.label(theme::muted("No card on any shelf matches.").size(12.5));
        return None;
    }
    ui.vertical(|ui| {
        ui.label(theme::muted("Nothing here yet").size(12.5));
        ui.horizontal(|ui| {
            for &table in shelf.makes() {
                let said = format!("New {}", table.replace('_', " "));
                if ui::controls::marked(ui, Mark::Plus, said).clicked() {
                    picked = Some(Picked::Make(table));
                }
            }
            if shelf == Shelf::Things && ui::controls::button(ui, "Import a model…").clicked() {
                picked = Some(Picked::ImportModel);
            }
        });
    });
    picked
}

fn asked_of(catalogue: &Catalogue) -> Asked {
    match &catalogue.opened {
        Some((group, _)) => Asked::KindsIn(group.clone()),
        None if !searched_in(catalogue).is_empty() => Asked::EveryShelf,
        None => Asked::Shelf(catalogue.shelf, catalogue.narrowing.clone()),
    }
}

fn searched_in(catalogue: &Catalogue) -> String {
    catalogue.search.trim().to_lowercase()
}

/// The shelves, the search across all of them and the button that opens every card: whether the search was just confirmed.
fn bar(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) -> bool {
    let armed = editor.views.area.view(view_key).drawing.armed();
    let armed_shelf = armed.map(|armed| shelf_of(snapshot, armed));
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    let mut confirmed = false;
    ui.horizontal_wrapped(|ui| {
        for &shelf in Shelf::VARIANTS {
            let lit = catalogue.shelf == shelf && catalogue.search.is_empty();
            let response = ui::chip::mode_marked(ui, shelf.icon(), shelf.as_ref(), lit);
            shown::catalogue(ui.ctx(), |shown| {
                shown.shelves.push((shelf.into(), response.rect));
            });
            if armed_shelf == Some(shelf) {
                let under = response.rect.left_bottom() + Vec2::new(4.0, 2.0);
                ui.painter().line_segment(
                    [under, under + Vec2::new(response.rect.width() - 8.0, 0.0)],
                    EStroke::new(2.0, theme::ACCENT),
                );
            }
            if response.clicked() {
                if catalogue.shelf != shelf {
                    catalogue.narrowing = Narrowing::All;
                }
                catalogue.shelf = shelf;
                catalogue.search.clear();
                catalogue.opened = None;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.set_height(ROW);
        if let Some((_, name)) = &catalogue.opened {
            let back = ui::controls::marked(ui, Mark::Back, format!("In {name}"));
            if back.on_hover_text("Back to the shelf").clicked() {
                catalogue.opened = None;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let browse = ui::chip::mode(ui, "Browse all", catalogue.browse_all)
                .on_hover_text("Every card by name, over the stage");
            if browse.clicked() {
                catalogue.browse_all = !catalogue.browse_all;
            }
            shown::catalogue(ui.ctx(), |shown| {
                shown.browse_all = Some((catalogue.browse_all, browse.rect));
            });
            ui.scope(|ui| {
                ui.set_width(ui.available_width());
                let key = EditorKey::SearchCatalogue.cap();
                let response = ui
                    .push_id((view_key, "catalogue search"), |ui| {
                        input::search(ui, &mut catalogue.search, "Search every shelf", Some(&key))
                    })
                    .inner;
                confirmed = !catalogue.search.is_empty()
                    && response.lost_focus()
                    && ui.input(|input| EditorKey::Confirm.pressed(input));
                shown::catalogue(ui.ctx(), |shown| shown.search = response.rect);
                if std::mem::take(&mut catalogue.focus_search) {
                    response.request_focus();
                    input::select_all(ui.ctx(), response.id, &catalogue.search);
                }
                if response.changed() {
                    catalogue.opened = None;
                }
            });
        });
    });
    let shelf = catalogue.shelf;
    shown::catalogue(ui.ctx(), |shown| shown.shelf = shelf.into());
    confirmed
}

/// The list that narrows the shelf picked, where it can be.
fn narrowing(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let work = editor.work.clone();
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    let shelf = catalogue.shelf;
    let asked = (snapshot.made, shelf);
    let listed = catalogue.folders.keep_up(asked, |_, _| {
        let snapshot = snapshot.clone();
        LISTING.work_out(&work, move |off| ShelfFolders::of(&snapshot, shelf, off))
    });
    let of_shelf = listed
        .as_deref()
        .filter(|listed| listed.question.1 == shelf);
    let none = ShelfFolders::default();
    let ShelfFolders { folders, titles } = of_shelf.map_or(&none, |listed| &listed.answer);
    let choices: Vec<Narrowing> = (shelf.narrowings().iter().cloned())
        .chain(folders.iter().cloned().map(Narrowing::Folder))
        .collect();
    if choices.is_empty() {
        return;
    }
    let said = catalogue.narrowing.said(shelf, titles);
    let list = ui::controls::combo((view_key, "catalogue narrowing"))
        .selected_text(said.clone())
        .named("Narrow the shelf")
        .width(ui.available_width().min(150.0))
        .truncate()
        .show_ui(ui, |ui| {
            for choice in &choices {
                let lit = *choice == catalogue.narrowing;
                if ui
                    .selectable_label(lit, choice.said(shelf, titles))
                    .clicked()
                {
                    catalogue.narrowing = choice.clone();
                    catalogue.search.clear();
                    catalogue.opened = None;
                }
            }
        });
    shown::catalogue(ui.ctx(), |shown| {
        shown.narrowing = Some((said, list.response.rect));
    });
}

impl ShelfFolders {
    /// The folders the files of `shelf` lie in, where its list narrows to folders: those of props
    /// for the things, of creatures and people for the life.
    fn of(snapshot: &AreaSnapshot, shelf: Shelf, _: &OffFrame) -> ShelfFolders {
        let paths = match shelf {
            Shelf::Things => snapshot.reader.paths_of::<PropDef>(),
            Shelf::Life => snapshot.reader.paths_of::<NpcDef>(),
            Shelf::Ground | Shelf::Build | Shelf::Places => return ShelfFolders::default(),
        };
        let mut folders: Vec<String> = paths
            .iter()
            .map(|path| parent_of(path).to_owned())
            .filter(|folder| !folder.is_empty() && !rows::is_starters_folder(folder))
            .collect();
        folders.sort();
        folders.dedup();
        ShelfFolders {
            titles: group_titles(folders.iter()),
            folders,
        }
    }
}

/// The cards `asked` for that `searched` finds, as last listed.
fn list(
    kept: &mut KeptAnswer<CardQuestion, ListedCards>,
    work: &Work,
    snapshot: &AreaSnapshot,
    asked: &Asked,
    searched: &str,
) -> Option<Arc<Answered<CardQuestion, ListedCards>>> {
    let question = CardQuestion {
        made: snapshot.made,
        asked: asked.clone(),
        searched: searched.to_owned(),
    };
    kept.keep_up(question, |question, stands| {
        let every = stands
            .filter(|stands| {
                (stands.question.made, &stands.question.asked) == (question.made, &question.asked)
            })
            .map(|stands| stands.answer.every.clone());
        let (snapshot, question) = (snapshot.clone(), question.clone());
        LISTING.work_out(work, move |off| {
            let every = every.unwrap_or_else(|| listed(&snapshot, &question.asked, off));
            ListedCards::among(every, &question)
        })
    })
}

impl CardQuestion {
    fn asks_for(&self, asked: &Asked, searched: &str) -> bool {
        self.asked == *asked && self.searched == searched
    }
}

impl ListedCards {
    fn among(every: Arc<[Card]>, question: &CardQuestion) -> ListedCards {
        let found = if question.searched.is_empty() {
            every.clone()
        } else {
            found_among(&every, question)
        };
        let mut by_word: Vec<Range<usize>> = Vec::new();
        for group in found.chunk_by(|a, b| first_word(&a.name) == first_word(&b.name)) {
            let start = by_word.last().map_or(0, |before| before.end);
            by_word.push(start..start + group.len());
        }
        ListedCards {
            every,
            found,
            by_word,
        }
    }
}

/// The cards of `among` that are found by their names and folders, the nearest first unless they are
/// asked for by name.
fn found_among(among: &[Card], question: &CardQuestion) -> Arc<[Card]> {
    let called: Vec<String> = among
        .iter()
        .map(|card| format!("{} {}", card.name, title_of_file(&card.folder)))
        .collect();
    let sought = Sought::of(&question.searched);
    let called = called.iter().map(String::as_str);
    let found = match question.asked {
        Asked::ByName => sought.in_order(called),
        _ => sought.best_first(called),
    };
    found
        .into_iter()
        .map(|place| among[place].clone())
        .collect()
}

/// The cards `asked` for, whatever is searched for among them.
fn listed(snapshot: &AreaSnapshot, asked: &Asked, _: &OffFrame) -> Arc<[Card]> {
    let every = || {
        (Shelf::VARIANTS.iter())
            .flat_map(|shelf| shelf_cards(snapshot, *shelf, &Narrowing::All))
            .collect::<Vec<Card>>()
    };
    let cards = match asked {
        Asked::Shelf(shelf, narrowing) => shelf_cards(snapshot, *shelf, narrowing),
        Asked::KindsIn(group) => kinds_in(snapshot, group),
        Asked::EveryShelf => every(),
        Asked::ByName => {
            let mut cards = every();
            cards.sort_by_key(|card| card.name.to_lowercase());
            cards.dedup_by(|a, b| a.armed == b.armed);
            cards
        }
    };
    cards.into()
}

/// The card of a file at `path`, picked up as `armed`.
fn file_card(snapshot: &AreaSnapshot, armed: Armed, path: &str) -> Card {
    let refused = (!loads(snapshot, path))
        .then(|| format!("{} doesn't load; Problems says why", snapshot.called(path)));
    Card {
        name: armed.name(&snapshot.names),
        armed,
        refused,
        mark: CardMark::Plain,
        folder: parent_of(path).to_owned(),
    }
}

fn ready_card(card: ReadyCard) -> Card {
    Card {
        armed: Armed::Ready(card),
        name: card.title().to_owned(),
        refused: None,
        mark: CardMark::Plain,
        folder: String::new(),
    }
}

/// The cards of `shelf` in its own order, as `narrowing` narrows it: by name within each kind,
/// and by how much the area uses each where the list says *In this area*.
fn shelf_cards(snapshot: &AreaSnapshot, shelf: Shelf, narrowing: &Narrowing) -> Vec<Card> {
    let content = &snapshot.content;
    let files = |table: &'static str| -> Vec<Card> {
        let mut cards: Vec<Card> = paths_of(&snapshot.reader, table)
            .iter()
            .filter(|path| {
                table != PropDef::TABLE
                    || content
                        .by_path::<PropDef>(path)
                        .is_none_or(|prop| Shelf::of_prop(prop.get(content)) == shelf)
            })
            .map(|path| file_card(snapshot, Armed::File(path.clone()), path))
            .collect();
        cards.sort_by_key(|card| card.name.to_lowercase());
        cards
    };
    let prop_where = |card: &Card, holds: fn(&PropDef) -> bool| match &card.armed {
        Armed::File(path) | Armed::Harvest(path) => content
            .by_path::<PropDef>(path)
            .is_some_and(|prop| holds(prop.get(content))),
        _ => false,
    };
    let mut cards = Vec::new();
    match shelf {
        Shelf::Ground => {
            cards.push(Card {
                armed: Armed::Shape,
                name: Armed::Shape.name(&snapshot.names),
                refused: None,
                mark: CardMark::Plain,
                folder: String::new(),
            });
            cards.extend(files(TerrainDef::TABLE));
            cards.extend(files(LiquidDef::TABLE));
        }
        Shelf::Build => {
            for table in [
                BuildingDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                WayDef::TABLE,
            ] {
                cards.extend(files(table));
            }
            cards.extend(files(PropDef::TABLE));
        }
        Shelf::Things => {
            cards.extend(files(PropDef::TABLE));
            cards.push(ready_card(ReadyCard::Spot));
            cards.extend(group_cards(snapshot));
        }
        Shelf::Life => {
            cards.extend(files(NpcDef::TABLE));
            let mut harvested: Vec<Card> = (snapshot.reader.paths_of::<PropDef>().iter())
                .filter(|path| {
                    content
                        .by_path::<PropDef>(path)
                        .is_some_and(|prop| prop.get(content).harvest.is_some())
                })
                .map(|path| file_card(snapshot, Armed::Harvest(path.clone()), path))
                .collect();
            harvested.sort_by_key(|card| card.name.to_lowercase());
            cards.extend(harvested);
        }
        Shelf::Places => cards.extend(
            (ReadyCard::VARIANTS.iter())
                .filter(|card| card.shelf() == Shelf::Places)
                .map(|card| ready_card(*card)),
        ),
    }
    match narrowing {
        Narrowing::All => {}
        Narrowing::Table(table) => cards.retain(|card| match &card.armed {
            Armed::File(path) => table_of(path) == Some(*table),
            _ => false,
        }),
        Narrowing::Openings => cards.retain(|card| prop_where(card, |def| def.opening.is_some())),
        Narrowing::GivesLight => cards.retain(|card| prop_where(card, |def| def.light.is_some())),
        Narrowing::Groups => cards.retain(|card| card.mark != CardMark::Plain),
        Narrowing::Folder(folder) => cards.retain(|card| card.folder == *folder),
        Narrowing::InThisArea => {
            let used = used_here(snapshot);
            cards.retain(|card| used.contains_key(&card.armed));
            cards.sort_by(|a, b| used[&b.armed].cmp(&used[&a.armed]));
        }
    }
    cards
}

/// How many times the scene of the snapshot lays what each card lays.
fn used_here(snapshot: &AreaSnapshot) -> HashMap<Armed, usize> {
    let mut used = HashMap::new();
    for (_, module) in snapshot.doc.modules_by_id() {
        if let Some(card) = Armed::of_module(module, &snapshot.reader) {
            *used.entry(card).or_default() += 1;
        }
    }
    used
}

/// The cards of groups: every named group of every area, which lays plain things, and every
/// saved group, which lays a copy that follows its file.
fn group_cards(snapshot: &AreaSnapshot) -> Vec<Card> {
    let content = &snapshot.content;
    let mut copies: HashMap<&str, usize> = HashMap::new();
    let mut cards = Vec::new();
    for (area, def) in content.table::<AreaDef>().iter() {
        let path = area.path(content);
        nodes::walk(&def.scene, &mut |_, node| match node {
            SceneNode::Module(module) => {
                if let AreaModule::Group(copy) = module.as_ref() {
                    *copies.entry(copy.based_on.path(content)).or_default() += 1;
                }
            }
            SceneNode::Group(group) => {
                let things = things_in(&group.children);
                if let (Some(name), true) = (&group.name, things > 0) {
                    cards.push(Card {
                        armed: Armed::AreaGroup {
                            area: path.to_owned(),
                            name: name.clone(),
                        },
                        name: name.clone(),
                        refused: None,
                        mark: CardMark::Group { things },
                        folder: snapshot.called(path),
                    });
                }
            }
        });
    }
    cards.sort_by_key(|card| card.name.to_lowercase());
    cards.dedup_by(|a, b| a.armed == b.armed);
    let mut saved: Vec<Card> = (snapshot.reader.paths_of::<GroupDef>().iter())
        .map(|path| Card {
            mark: CardMark::Saved {
                copies: copies.get(path.as_str()).copied().unwrap_or(0),
            },
            ..file_card(snapshot, Armed::File(path.clone()), path)
        })
        .collect();
    saved.sort_by_key(|card| card.name.to_lowercase());
    saved.extend(cards);
    saved
}

fn things_in(nodes: &[SceneNode]) -> usize {
    let things = nodes.iter().map(|node| match node {
        SceneNode::Module(_) => 1,
        SceneNode::Group(group) => things_in(&group.children),
    });
    things.sum()
}

/// The kinds the group of the card `group` holds, one card each.
fn kinds_in(snapshot: &AreaSnapshot, group: &Armed) -> Vec<Card> {
    let held = held_in(&snapshot.content, group);
    let mut cards: Vec<Card> = Vec::new();
    nodes::walk(&held, &mut |_, node| {
        let module = node.as_module();
        let Some(armed) = module.and_then(|module| Armed::of_module(module, &snapshot.reader))
        else {
            return;
        };
        if cards.iter().any(|card| card.armed == armed) {
            return;
        }
        cards.push(match &armed {
            Armed::File(path) | Armed::Harvest(path) => {
                let path = path.clone();
                file_card(snapshot, armed, &path)
            }
            Armed::Ready(card) => ready_card(*card),
            _ => return,
        });
    });
    cards
}

/// What the group of the card `group` holds, nothing for any other card.
pub(crate) fn held_in(content: &Content, group: &Armed) -> Vec<SceneNode> {
    match group {
        Armed::AreaGroup { area, name } => content
            .by_path::<AreaDef>(area)
            .and_then(|id| {
                let mut found = None;
                nodes::walk(&id.get(content).scene, &mut |_, node| {
                    if found.is_none() && nodes::is_group(node) && node.name() == Some(name) {
                        found = Some(node.children().to_vec());
                    }
                });
                found
            })
            .unwrap_or_default(),
        Armed::File(path) => content
            .by_path::<GroupDef>(path)
            .map(|id| id.get(content).children.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The shelf the card `armed` lies on.
fn shelf_of(snapshot: &AreaSnapshot, armed: &Armed) -> Shelf {
    match armed {
        Armed::Shape => Shelf::Ground,
        Armed::Ready(card) => card.shelf(),
        Armed::Harvest(_) => Shelf::Life,
        Armed::AreaGroup { .. } | Armed::Copied => Shelf::Things,
        Armed::File(path) => match table_of(path) {
            Some(PropDef::TABLE) => (snapshot.content.by_path::<PropDef>(path))
                .map_or(Shelf::Things, |prop| {
                    Shelf::of_prop(prop.get(&snapshot.content))
                }),
            Some(table) => (Shelf::VARIANTS.iter().copied())
                .find(|shelf| shelf.tables().contains(&table))
                .unwrap_or(Shelf::Things),
            None => Shelf::Things,
        },
    }
}

/// Whether the file at `path` loads in the game the snapshot shows.
fn loads(snapshot: &AreaSnapshot, path: &str) -> bool {
    let content = &snapshot.content;
    let loaded = |table: &str| -> bool {
        match table {
            PropDef::TABLE => content.by_path::<PropDef>(path).is_some(),
            GroupDef::TABLE => snapshot.has_group(path),
            TerrainDef::TABLE => content.by_path::<TerrainDef>(path).is_some(),
            LiquidDef::TABLE => content.by_path::<LiquidDef>(path).is_some(),
            WayDef::TABLE => content.by_path::<WayDef>(path).is_some(),
            WallDef::TABLE => content.by_path::<WallDef>(path).is_some(),
            FloorDef::TABLE => content.by_path::<FloorDef>(path).is_some(),
            BuildingDef::TABLE => content.by_path::<BuildingDef>(path).is_some(),
            NpcDef::TABLE => content.by_path::<NpcDef>(path).is_some(),
            _ => false,
        }
    };
    table_of(path).is_some_and(loaded)
}

/// The paths of the game's files of `table`.
fn paths_of<'r>(reader: &'r FolderReader, table: &str) -> &'r [String] {
    match table {
        PropDef::TABLE => reader.paths_of::<PropDef>(),
        GroupDef::TABLE => reader.paths_of::<GroupDef>(),
        TerrainDef::TABLE => reader.paths_of::<TerrainDef>(),
        LiquidDef::TABLE => reader.paths_of::<LiquidDef>(),
        WayDef::TABLE => reader.paths_of::<WayDef>(),
        WallDef::TABLE => reader.paths_of::<WallDef>(),
        FloorDef::TABLE => reader.paths_of::<FloorDef>(),
        BuildingDef::TABLE => reader.paths_of::<BuildingDef>(),
        NpcDef::TABLE => reader.paths_of::<NpcDef>(),
        _ => &[],
    }
}

/// A card where `response` is had: its picture over its name, outlined when it is the one held,
/// and crossed out with the reason when its file doesn't load.
fn show_card(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    card: &Card,
    lit: bool,
    response: egui::Response,
    decodes: &mut u32,
) -> egui::Response {
    let rect = response.rect;
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            card.refused.is_none(),
            lit,
            &card.name,
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::RAISED);
    let stroke = if lit {
        EStroke::new(2.0, theme::ACCENT)
    } else if response.hovered() && card.refused.is_none() {
        EStroke::new(1.0, theme::TEXT)
    } else {
        EStroke::new(1.0, theme::BORDER)
    };
    painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    let under = card.mark.says();
    let side = CARD.y - 22.0 - under.as_ref().map_or(0.0, |_| UNDER_NAME);
    let art = ERect::from_min_size(
        egui::pos2(rect.center().x - side / 2.0, rect.min.y + 4.0),
        Vec2::splat(side),
    );
    art_of(editor, ui, snapshot, &card.armed, art, decodes);
    let ink = if card.refused.is_some() {
        theme::DANGER
    } else {
        theme::TEXT
    };
    ui::paint::text_within(
        &painter,
        egui::Pos2::new(rect.center().x, art.max.y + 9.0),
        egui::Align2::CENTER_CENTER,
        &card.name,
        egui::FontId::proportional(11.0),
        ink,
        CARD.x - 8.0,
    );
    if let Some(under) = under {
        ui::paint::text_within(
            &painter,
            egui::Pos2::new(rect.center().x, rect.max.y - 8.0),
            egui::Align2::CENTER_CENTER,
            &under,
            egui::FontId::proportional(10.0),
            theme::MUTED,
            CARD.x - 8.0,
        );
    }
    if card.mark != CardMark::Plain {
        let corner =
            ERect::from_min_size(rect.right_top() + Vec2::new(-18.0, 4.0), Vec2::splat(14.0));
        let mark = match card.mark {
            CardMark::Saved { .. } => Mark::Link,
            _ => Mark::Folder,
        };
        mark.paint(&painter, corner, theme::MUTED);
    }
    let says = match (&card.refused, &card.armed, &card.mark) {
        (Some(why), _, _) => {
            painter.line_segment(
                [art.left_top(), art.right_bottom()],
                EStroke::new(1.5, theme::DANGER),
            );
            why.clone()
        }
        (None, _, CardMark::Saved { .. }) => {
            format!("{} · {}", card.name, card.mark.says().unwrap_or_default())
        }
        (None, _, CardMark::Group { things }) => format!(
            "{} · a group of {} · {things} thing{}",
            card.name,
            card.folder,
            ui::words::plural(*things)
        ),
        (None, Armed::Harvest(_), _) => {
            format!("{} · grows again where it is harvested", card.name)
        }
        (None, _, _) => card.name.clone(),
    };
    response.on_hover_text(says)
}

/// A card's picture: a prop's or a group's thumbnail, a terrain's picture, else the icon of what it is, which
/// also stands in for a picture until one of the frame's `decodes` is left to decode it with.
pub(super) fn art_of(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    armed: &Armed,
    art: ERect,
    decodes: &mut u32,
) {
    if !ui.is_rect_visible(art) {
        return;
    }
    let painter = ui.painter_at(art);
    let table = match armed {
        Armed::File(path) | Armed::Harvest(path) => table_of(path),
        Armed::Shape => Some(TerrainDef::TABLE),
        Armed::Ready(_) => None,
        Armed::AreaGroup { .. } | Armed::Copied => Some(GroupDef::TABLE),
    };
    let renders = &mut editor.form.thumbnails.renders.props;
    let pictured = match (armed, table) {
        (Armed::File(path) | Armed::Harvest(path), Some(PropDef::TABLE)) => renders.thumbnail(path),
        (Armed::File(_) | Armed::AreaGroup { .. }, Some(GroupDef::TABLE | BuildingDef::TABLE)) => {
            renders.of_card(armed)
        }
        (Armed::File(path), Some(TerrainDef::TABLE)) => snapshot
            .content
            .by_path::<TerrainDef>(path)
            .and_then(|terrain| terrain.get(&snapshot.content).picture.as_ref())
            .and_then(|picture| editor.thumb_within(ui.ctx(), &picture.image.path(), decodes))
            .map(|thumb| thumb.texture.id()),
        _ => None,
    };
    if let Some(texture) = pictured {
        painter.image(texture, art, crate::thumbs::FULL_UV, egui::Color32::WHITE);
        return;
    }
    if editor.form.thumbnails.renders.props.at_work() {
        ui.ctx().request_repaint();
    }
    painter.rect_filled(art, 3.0, theme::INPUT);
    if *armed == Armed::Shape {
        Mark::Raise.paint(&painter, art.shrink(art.width() * 0.3), theme::TEXT);
        return;
    }
    let icon = match armed {
        Armed::Ready(card) => Some(card.icon()),
        _ => table.map(icons::of_table),
    };
    if let Some(icon) = icon {
        icon.paint(&painter, art.shrink(art.width() * 0.25), IconTone::Normal);
    }
}

/// Makes a new file of `table`, picks its card up, and opens it with its name up for typing.
fn make(editor: &mut Editor, view_key: &str, table: &str) {
    match rows::new_file(editor, table, &rows::unnamed(table)) {
        Ok(path) => {
            arm(editor, view_key, Armed::File(path.clone()));
            naming::begin(editor, &path);
        }
        Err(why) => editor.warn(why),
    }
}

/// The hotbar, and at the right what narrows the shelf, what keeps the card in hand and where the
/// catalogue docks: over the hotbar where both don't fit beside each other.
fn first_row(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    armed: Option<&Armed>,
) -> Option<Armed> {
    let room = ui.available_width();
    if room - TOOLS < LEAST_HOTBAR {
        tools(editor, ui, view_key, snapshot, armed);
        return show_hotbar(editor, ui, snapshot, armed, room);
    }
    ui.horizontal_top(|ui| {
        let picked = ui
            .vertical(|ui| {
                ui.set_width(room - TOOLS);
                show_hotbar(editor, ui, snapshot, armed, room - TOOLS)
            })
            .inner;
        tools(editor, ui, view_key, snapshot, armed);
        picked
    })
    .inner
}

/// The room of what stands right of the hotbar, and the least the hotbar stands beside it in.
const TOOLS: f32 = 370.0;
const LEAST_HOTBAR: f32 = SLOTS as f32 * (NARROWEST_SLOT + GAP);

/// How wide a slot of the hotbar is in the narrowest row of all of them, and at the most.
const NARROWEST_SLOT: f32 = 40.0;
const WIDEST_SLOT: f32 = 132.0;
/// How many slots stand beside each other where not all of them do.
const SLOTS_A_ROW: usize = 3;

/// How wide each slot is of a hotbar that has `room`, with `gap` between them.
fn slot_width(room: f32, gap: f32) -> f32 {
    let width = |slots: usize| ((room + gap) / slots as f32 - gap).floor();
    let all = width(SLOTS);
    let each = if all < NARROWEST_SLOT {
        width(SLOTS_A_ROW)
    } else {
        all
    };
    each.min(WIDEST_SLOT)
}

fn tools(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    armed: Option<&Armed>,
) {
    let hotbar = hotbar(editor);
    let lit_slot = armed.and_then(|armed| hotbar.slot_of(armed));
    let (mut kept, was) = (None, side(editor));
    let mut at = Edge::from(was);
    ui.horizontal(|ui| {
        ui.set_height(ROW);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let docks = ui
                .scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let size = Vec2::new(4.0 * ROW, ROW);
                    let row = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, row, |ui| dock_buttons(ui, &mut at))
                        .inner
                })
                .inner;
            shown::catalogue(ui.ctx(), |shown| {
                let sides = docks.map(|(edge, rect)| (CatalogueSide::from(edge), rect));
                shown.docks = sides
                    .map(|(side, rect)| (side.into(), side == was, rect))
                    .to_vec();
            });
            let on = lit_slot.is_some_and(|slot| hotbar.kept(slot));
            let keep = ui
                .add_enabled_ui(lit_slot.is_some(), |ui| {
                    ui::chip::mode_marked(ui, Mark::Lock.icon(), "Keep", on)
                })
                .inner
                .on_disabled_hover_text("Pick a card up to keep it at its number");
            shown::catalogue(ui.ctx(), |shown| shown.keep = Some(keep.rect));
            if keep.clicked() {
                kept = lit_slot;
            }
            narrowing(editor, ui, view_key, snapshot);
        });
    });
    if at != was.into() {
        editor.remember(|game| game.catalogue_side = at.into());
    }
    if let Some(slot) = kept {
        keep(editor, slot);
    }
}

/// The hotbar: nine slots, each picked up by its digit, and *Keep*, which holds the lit slot's
/// card at its number. Gives the card of a slot clicked.
fn show_hotbar(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    armed: Option<&Armed>,
    room: f32,
) -> Option<Armed> {
    let hotbar = hotbar(editor);
    let lit_slot = armed.and_then(|armed| hotbar.slot_of(armed));
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(room);
        let width = slot_width(room, ui.spacing().item_spacing.x);
        for slot in 0..SLOTS {
            let held = hotbar.slot(slot);
            let lit = held.is_some() && Some(slot) == lit_slot;
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, ROW - 2.0), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let fill = if lit {
                theme::ACCENT_SOFT
            } else {
                theme::RAISED
            };
            painter.rect_filled(rect, 3.0, fill);
            if lit {
                painter.rect_stroke(
                    rect,
                    3.0,
                    EStroke::new(1.0, theme::ACCENT),
                    egui::StrokeKind::Inside,
                );
            }
            painter.text(
                rect.left_center() + Vec2::new(5.0, 0.0),
                egui::Align2::LEFT_CENTER,
                (slot + 1).to_string(),
                egui::FontId::proportional(10.5),
                theme::MUTED,
            );
            let Some(card) = held else {
                continue;
            };
            let name = card.name(&snapshot.names);
            ui::paint::text_within(
                &painter,
                rect.left_center() + Vec2::new(16.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &name,
                egui::FontId::proportional(11.5),
                theme::TEXT,
                width - 20.0 - if hotbar.kept(slot) { 12.0 } else { 0.0 },
            );
            if hotbar.kept(slot) {
                let pin = ERect::from_center_size(
                    rect.right_center() - Vec2::new(9.0, 0.0),
                    Vec2::splat(10.0),
                );
                Mark::Pin.paint(&painter, pin, theme::MUTED);
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, lit, &name)
            });
            shown::catalogue(ui.ctx(), |shown| {
                shown.hotbar.push(ShownSlot {
                    digit: slot as u8 + 1,
                    kind: card.key(),
                    kept: hotbar.kept(slot),
                    armed: lit,
                    rect,
                });
            });
            let said = if hotbar.kept(slot) {
                format!("{name} · kept at {}", slot + 1)
            } else {
                name
            };
            if response.on_hover_text(said).clicked() {
                picked = Some(card.clone());
            }
        }
    });
    picked
}

/// The keys of the catalogue while the stage has them: a digit picks up a hotbar slot's card,
/// and the search key puts the caret in the search.
pub fn keys(editor: &mut Editor, input: &egui::InputState, view_key: &str) {
    if EditorKey::SearchCatalogue.pressed(input) {
        editor.views.area.view_mut(view_key).catalogue.focus_search = true;
    }
    if let Some(slot) = EditorKey::Pick.digit(input)
        && let Some(card) = hotbar(editor).slot(slot).cloned()
    {
        arm(editor, view_key, card);
    }
}

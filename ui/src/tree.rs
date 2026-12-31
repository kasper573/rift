//! A tree of rows that draws only the rows in view, however many it lists: a flat list of lines,
//! each knowing how deep it lies and whether it is an open or closed folder, laid out a row each.
//! The tree brings selection by click, range and toggle, keyboard navigation, opening and closing
//! folders, dragging rows to a spot between or into others, a menu on the rows or on the room
//! below them, and scrolling a row into view. What a row shows is drawn by the caller. As a list,
//! its folders are the headings of groups, and its rows may stand side by side as cards.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, OnceLock};

use egui::style::ScrollAnimation;
use egui::{
    Align, Event, EventFilter, Id, Key, Layout, Modifiers, Pos2, Rect, Response, Sense,
    SetOpenCommand, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};

use crate::glyph::Mark;
use crate::{ink, keys, theme};

/// What a listed row stands for, by which its tree finds it: cheap to copy where a tree lists many
/// rows, since listing them copies each. Whoever holds on to a row holds its name.
pub trait RowKey: Clone + Eq + Hash {
    fn name(&self) -> Cow<'_, str>;
    /// The key whose name is `name`, none where no row goes by it.
    fn named(name: &str) -> Option<Self>;
}

impl RowKey for String {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }

    fn named(name: &str) -> Option<String> {
        Some(name.to_owned())
    }
}

impl RowKey for Arc<str> {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }

    fn named(name: &str) -> Option<Arc<str>> {
        Some(name.into())
    }
}

/// A row as the tree lists it: what it stands for, how many folders deep it lies, and whether it
/// is a folder and open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeLine<K = String> {
    pub id: K,
    pub depth: usize,
    pub folder: bool,
    pub open: bool,
}

/// The lines a tree lists, in order, each found by its id at once.
#[derive(Clone, Debug)]
pub struct TreeList<K = String> {
    lines: Vec<TreeLine<K>>,
    /// Where each line lies, worked out once something asks.
    at: OnceLock<HashMap<K, usize>>,
}

impl<K> Default for TreeList<K> {
    fn default() -> TreeList<K> {
        TreeList {
            lines: Vec::new(),
            at: OnceLock::new(),
        }
    }
}

impl<K: RowKey> TreeList<K> {
    pub fn new(lines: Vec<TreeLine<K>>) -> TreeList<K> {
        TreeList {
            lines,
            at: OnceLock::new(),
        }
    }

    pub fn lines(&self) -> &[TreeLine<K>] {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Where the line of `id` lies among the lines.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        let at = self.at.get_or_init(|| {
            let lines = self.lines.iter().enumerate();
            lines
                .map(|(index, line)| (line.id.clone(), index))
                .collect()
        });
        at.get(&K::named(id)?).copied()
    }

    pub fn get(&self, id: &str) -> Option<&TreeLine<K>> {
        self.index_of(id).map(|index| &self.lines[index])
    }

    /// The folder line `id` lies in, the nearest line above it one folder shallower.
    pub fn parent_of(&self, id: &str) -> Option<&TreeLine<K>> {
        let index = self.index_of(id)?;
        let depth = self.lines[index].depth.checked_sub(1)?;
        self.lines[..index]
            .iter()
            .rev()
            .find(|line| line.depth == depth)
    }
}

/// Where dragged rows would land: before or after a row, into a folder, or below every row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropSpot {
    Before(String),
    Into(String),
    After(String),
    End,
}

/// A tree's own state between frames: what is selected, the row a range is picked from, the row
/// the keys move from, a row to scroll into view, what is being dragged, and where it scrolled.
#[derive(Clone, Debug, Default)]
pub struct TreeState {
    selected: Vec<String>,
    anchor: Option<String>,
    cursor: Option<String>,
    /// A row to scroll into view, and where in the view it goes: none to scroll no further than
    /// it takes.
    scroll_to: Option<(String, Option<Align>)>,
    drag: Option<Drag>,
    key_menu: Option<KeyMenu>,
    /// How tall a stretch of the rows showed, last frame.
    viewport: f32,
}

/// The menu the keys opened on a row.
#[derive(Clone, Debug)]
struct KeyMenu {
    row: String,
    stage: KeyMenuStage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyMenuStage {
    Asked,
    Opened,
    /// The keys have gone on from the tree into the menu.
    Entered,
}

#[derive(Clone, Debug)]
struct Drag {
    rows: Vec<String>,
    cancelled: bool,
    /// The closed folder the drag has rested on, and since when.
    resting: Option<(String, f64)>,
}

impl TreeState {
    pub fn selected(&self) -> &[String] {
        &self.selected
    }

    /// Selects `ids`, the last of them where the keys move from.
    pub fn select(&mut self, ids: Vec<String>) {
        self.cursor = ids.last().cloned();
        self.anchor = self.cursor.clone();
        self.selected = ids;
    }

    /// Has every row it keeps by its id go where `follow` has it, letting go of those that are gone.
    pub fn follow(&mut self, follow: &dyn Fn(&str) -> Option<String>) {
        let keep = |id: Option<String>| id.and_then(|id| follow(&id));
        self.selected = self.selected.iter().filter_map(|id| follow(id)).collect();
        self.anchor = keep(self.anchor.take());
        self.cursor = keep(self.cursor.take());
        self.scroll_to = (self.scroll_to.take()).and_then(|(id, to)| Some((follow(&id)?, to)));
        self.key_menu = (self.key_menu.take()).and_then(|menu| {
            Some(KeyMenu {
                row: follow(&menu.row)?,
                ..menu
            })
        });
        if let Some(drag) = &mut self.drag {
            drag.rows = drag.rows.iter().filter_map(|id| follow(id)).collect();
        }
        self.drag.take_if(|drag| drag.rows.is_empty());
    }

    /// Scrolls the row of `id` to the middle of the tree at the next frame it is listed in.
    pub fn scroll_to(&mut self, id: &str) {
        self.scroll_to = Some((id.to_owned(), Some(Align::Center)));
    }
}

/// How a row is drawn this frame: selected, under the pointer, or where the keys move from while
/// the tree has the keys.
#[derive(Clone, Copy)]
struct RowLook {
    selected: bool,
    hovered: bool,
    cursor: bool,
    /// Whether a bar at its edge marks it too.
    barred: bool,
}

/// What the user did to the tree this frame.
#[derive(Debug)]
pub struct TreeOutput {
    /// The selection, when the user changed it.
    pub selected: Option<Vec<String>>,
    /// Rows opened with Enter or a double click.
    pub activated: Vec<String>,
    /// The row clicked to be picked alone, when it isn't a folder.
    pub clicked: Option<String>,
    /// The row the keys move from.
    pub cursor: Option<String>,
    /// Rows asked to open beside what is open, by the middle button or with Ctrl held as they are
    /// opened by keyboard.
    pub apart: Vec<String>,
    /// Folders the user opened or closed, each with whether it is now open.
    pub opened: Vec<(String, bool)>,
    /// The rows being dragged and where they would land, while the pointer is over the tree.
    pub dragging: Option<(Vec<String>, DropSpot)>,
    /// The rows being dragged, while the pointer is past the tree.
    pub dragged_out: Option<Vec<String>>,
    /// Rows dropped on the tree this frame, and where.
    pub dropped: Option<(Vec<String>, DropSpot)>,
    pub hovered: Option<String>,
    /// Whether the keys go to the tree.
    pub focused: bool,
    /// Every row drawn this frame, with where.
    pub rows: Vec<(String, Rect)>,
    /// The room the tree took on screen.
    pub rect: Rect,
}

/// A tree over `list`, drawn by row: each `height` tall, a folder's rows deeper by `indent`, and
/// below the rows `room` more rows' worth of empty room, whose menu is the tree's own.
pub struct VirtualTree<'a, K = String> {
    id: Id,
    list: &'a TreeList<K>,
    height: f32,
    indent: f32,
    room: usize,
    list_look: Option<ListLook>,
    caret_folds: bool,
}

/// How a tree reads as a list of things under the headings of their groups: marking a stretch
/// takes the things alone, and a marked row has a bar at its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListLook {
    /// How far in a thing stands, which has no caret of its own.
    pub inset: f32,
    /// The things as cards side by side rather than a row each.
    pub cards: Option<ListCards>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListCards {
    pub columns: usize,
    pub height: f32,
}

impl<K> Clone for VirtualTree<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for VirtualTree<'_, K> {}

impl<'a, K: RowKey> VirtualTree<'a, K> {
    pub fn new(id: Id, list: &'a TreeList<K>) -> VirtualTree<'a, K> {
        VirtualTree {
            id,
            list,
            height: 22.0,
            indent: 14.0,
            room: 3,
            list_look: None,
            caret_folds: false,
        }
    }

    pub fn row_height(self, height: f32) -> Self {
        VirtualTree { height, ..self }
    }

    pub fn indent(self, indent: f32) -> Self {
        VirtualTree { indent, ..self }
    }

    pub fn empty_room(self, rows: usize) -> Self {
        VirtualTree { room: rows, ..self }
    }

    /// Leaves folding to the caret and the keys: a click on a folder only selects it.
    pub fn caret_folds(self) -> Self {
        VirtualTree {
            caret_folds: true,
            ..self
        }
    }

    pub fn as_list(self, look: ListLook) -> Self {
        VirtualTree {
            list_look: Some(look),
            ..self
        }
    }

    /// Where the room `line`'s row gives what it shows starts, from the row's left edge.
    pub fn content_left(&self, line: &TreeLine<K>) -> f32 {
        match self.list_look {
            Some(look) if !line.folder => look.inset,
            _ => line.depth as f32 * self.indent + CARET,
        }
    }

    /// Draws the rows in view, each by `row` in the room right of its caret, and the menu `menu`
    /// on what a right click picks: the rows selected, or none on the room below them.
    pub fn show(
        self,
        ui: &mut Ui,
        state: &mut TreeState,
        mut row: impl FnMut(&mut Ui, &TreeLine<K>),
        mut menu: impl FnMut(&mut Ui, &[String]),
    ) -> TreeOutput {
        let VirtualTree {
            id,
            list,
            height,
            indent,
            room,
            list_look,
            caret_folds,
        } = self;
        let places = Places::of(list, height, list_look.and_then(|look| look.cards));
        ui.interact(
            ui.available_rect_before_wrap(),
            id,
            Sense::focusable_noninteractive(),
        );
        let mut out = TreeOutput {
            selected: None,
            activated: Vec::new(),
            clicked: None,
            cursor: None,
            apart: Vec::new(),
            opened: Vec::new(),
            dragging: None,
            dragged_out: None,
            dropped: None,
            hovered: None,
            focused: ui.memory(|memory| memory.has_focus(id)),
            rows: Vec::new(),
            rect: Rect::NOTHING,
        };
        if out.focused {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    id,
                    EventFilter {
                        tab: false,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        // A list goes one step back with it; a tree leaves that to its view.
                        escape: list_look.is_some(),
                    },
                );
            });
            keys_ui(ui, &places, list_look.is_some(), state, &mut out);
        }
        let scroll = egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false]);
        let asked = state
            .scroll_to
            .take()
            .and_then(|(target, align)| list.index_of(&target).map(|index| (index, align)));
        let hover = ui.input(|input| input.pointer.hover_pos());
        let shown = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                scroll.show_viewport(ui, |ui, view| {
                    let width = ui.available_width();
                    let origin = ui.max_rect().min;
                    let under = places.height();
                    ui.set_height(under + room as f32 * height);
                    if let Some((index, align)) = asked {
                        let row = places.rect(index, width).translate(origin.to_vec2());
                        ui.scroll_to_rect_animation(row, align, ScrollAnimation::none());
                        ui.ctx().request_repaint();
                    }
                    let seen = ui.clip_rect();
                    for index in places.within(view.y_range()) {
                        let line = &list.lines()[index];
                        let name = line.id.name();
                        let rect = places.rect(index, width).translate(origin.to_vec2());
                        let response =
                            ui.interact(rect, id.with(("row", &*name)), Sense::CLICK | Sense::DRAG);
                        let hovered =
                            hover.is_some_and(|at| rect.contains(at) && seen.contains(at));
                        let look = RowLook {
                            selected: holds(&state.selected, &name),
                            hovered: hovered && state.drag.is_none(),
                            cursor: out.focused && state.cursor.as_deref() == Some(&*name),
                            barred: list_look.is_some(),
                        };
                        paint_row(ui, rect, look);
                        let caret = Rect::from_min_size(
                            rect.min + Vec2::new(line.depth as f32 * indent, 0.0),
                            Vec2::new(CARET, rect.height()),
                        );
                        let left = rect.left() + self.content_left(line);
                        let mut inside = ui.new_child(
                            UiBuilder::new()
                                .max_rect(Rect::from_min_max(Pos2::new(left, rect.top()), rect.max))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        row(&mut inside, line);
                        let toggled = line.folder && caret_ui(ui, id, (&name, line.open), caret);
                        if toggled {
                            out.opened.push((name.to_string(), !line.open));
                        } else {
                            let folds = line.folder && !caret_folds;
                            pressed(ui, id, &places, state, (line, folds), &response, &mut out);
                        }
                        if state
                            .key_menu
                            .as_ref()
                            .is_some_and(|asked| asked.row == *name)
                        {
                            key_menu(ui, id, state, &response, &mut menu);
                        } else {
                            let opened = response.context_menu(|ui| menu(ui, &state.selected));
                            give_back_keys(ui, id, opened.is_some());
                        }
                        if hovered {
                            out.hovered = Some(name.to_string());
                        }
                        out.rows.push((name.into_owned(), rect));
                    }
                    let below = Rect::from_min_max(
                        origin + Vec2::new(0.0, under),
                        Pos2::new(origin.x + width, ui.max_rect().bottom().max(seen.bottom())),
                    );
                    if below.is_positive() {
                        let opened = ui
                            .interact(below, id.with("room"), Sense::CLICK)
                            .context_menu(|ui| menu(ui, &[]));
                        give_back_keys(ui, id, opened.is_some());
                    }
                })
            })
            .inner;
        out.rect = shown.inner_rect;
        state.viewport = shown.inner_rect.height();
        dragged(ui, list, state, &mut out);
        out.cursor = state.cursor.clone();
        out
    }
}

/// Gives the tree the keys again as `Esc` closes the menu that took them.
fn give_back_keys(ui: &Ui, id: Id, opened: bool) {
    if opened && ui.input(|input| keys::pressed(input, keys::CANCEL)) {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
}

/// Where a tree's lines stand in the room it scrolls: a row each, or as a list's cards, side by
/// side under the heading of their group.
struct Places<'a, K> {
    list: &'a TreeList<K>,
    height: f32,
    cards: Option<CardPlaces>,
}

struct CardPlaces {
    columns: usize,
    rows: Vec<CardRow>,
    row_of: Vec<usize>,
}

struct CardRow {
    top: f32,
    height: f32,
    lines: std::ops::Range<usize>,
}

impl<'a, K: RowKey> Places<'a, K> {
    fn of(list: &'a TreeList<K>, height: f32, cards: Option<ListCards>) -> Places<'a, K> {
        let cards = cards.map(|cards| {
            let mut rows: Vec<CardRow> = Vec::new();
            let mut row_of = Vec::with_capacity(list.len());
            for (index, line) in list.lines().iter().enumerate() {
                let joins = !line.folder
                    && rows.last().is_some_and(|row| {
                        row.lines.len() < cards.columns && !list.lines()[row.lines.start].folder
                    });
                if joins && let Some(row) = rows.last_mut() {
                    row.lines.end = index + 1;
                } else {
                    let top = rows.last().map_or(0.0, |row| row.top + row.height);
                    rows.push(CardRow {
                        top,
                        height: if line.folder { height } else { cards.height },
                        lines: index..index + 1,
                    });
                }
                row_of.push(rows.len() - 1);
            }
            CardPlaces {
                columns: cards.columns,
                rows,
                row_of,
            }
        });
        Places {
            list,
            height,
            cards,
        }
    }

    fn height(&self) -> f32 {
        match &self.cards {
            Some(cards) => cards.rows.last().map_or(0.0, |row| row.top + row.height),
            None => self.list.len() as f32 * self.height,
        }
    }

    /// Where the line at `index` stands in a room `width` wide.
    fn rect(&self, index: usize, width: f32) -> Rect {
        let Some(cards) = &self.cards else {
            let top = index as f32 * self.height;
            return Rect::from_min_size(Pos2::new(0.0, top), Vec2::new(width, self.height));
        };
        let row = &cards.rows[cards.row_of[index]];
        if self.list.lines()[index].folder {
            return Rect::from_min_size(Pos2::new(0.0, row.top), Vec2::new(width, row.height));
        }
        let card = width / cards.columns as f32;
        Rect::from_min_size(
            Pos2::new((index - row.lines.start) as f32 * card, row.top),
            Vec2::new(card, row.height),
        )
    }

    /// The lines that show between two heights.
    fn within(&self, view: egui::Rangef) -> std::ops::Range<usize> {
        let count = self.list.len();
        match &self.cards {
            Some(cards) => {
                let first = cards
                    .rows
                    .partition_point(|row| row.top + row.height <= view.min);
                let last = cards.rows.partition_point(|row| row.top < view.max);
                let start = cards.rows.get(first).map_or(count, |row| row.lines.start);
                let end = cards.rows[..last].last().map_or(0, |row| row.lines.end);
                start..end.max(start)
            }
            None => {
                let first = (view.min / self.height).floor().max(0.0) as usize;
                let last = (view.max / self.height).ceil().max(0.0) as usize;
                first.min(count)..last.min(count)
            }
        }
    }

    /// The line `rows` rows below the line at `from`, or above it.
    fn step(&self, from: usize, rows: isize) -> usize {
        let last = self.list.len().saturating_sub(1);
        let Some(cards) = &self.cards else {
            return from.saturating_add_signed(rows).min(last);
        };
        let row = cards.row_of[from];
        let to = row
            .saturating_add_signed(rows)
            .min(cards.rows.len().saturating_sub(1));
        if to == row {
            return from;
        }
        let across = from - cards.rows[row].lines.start;
        let lines = &cards.rows[to].lines;
        (lines.start + across).min(lines.end - 1)
    }
}

fn holds(rows: &[String], name: &str) -> bool {
    rows.iter().any(|row| row == name)
}

/// The room a folder's caret takes, left of what the row shows.
const CARET: f32 = 16.0;
const BAR: f32 = 3.0;
/// How long a drag rests on a closed folder before it opens.
const RESTING_OPENS: f64 = 0.5;

fn paint_row(ui: &Ui, rect: Rect, look: RowLook) {
    if look.selected && look.barred {
        ui.painter().rect_filled(rect, 3.0, ink::ink_wash(0.1));
        let bar = Rect::from_min_size(rect.min, Vec2::new(BAR, rect.height()));
        ui.painter().rect_filled(bar, 0.0, ink::RUBRIC);
    } else if look.selected {
        ui.painter().rect_filled(rect, 3.0, theme::SELECTION);
    } else if look.hovered {
        ui.painter()
            .rect_filled(rect, 3.0, ink::wash(theme::SELECTION, 0.4));
    }
    if look.cursor {
        ui.painter().rect_stroke(
            rect.shrink(0.5),
            3.0,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
    }
}

/// Draws a folder's caret: whether it was clicked.
fn caret_ui(ui: &mut Ui, id: Id, (name, open): (&str, bool), caret: Rect) -> bool {
    let response = ui.interact(caret, id.with(("caret", name)), Sense::CLICK);
    let mark = if open {
        Mark::CaretDown
    } else {
        Mark::CaretRight
    };
    let color = if response.hovered() {
        theme::TEXT
    } else {
        theme::FAINT
    };
    mark.paint(
        ui.painter(),
        Rect::from_center_size(caret.center(), Vec2::splat(10.0)),
        color,
    );
    response.clicked()
}

/// Takes a press on `line`'s row: a click selects it, alone, toggled with the command key or as
/// the range from the anchor with shift; a plain click on a row that `folds` opens or closes it;
/// a double click activates; a right click on a row not selected selects it alone; a drag starts
/// dragging the selection, or the row alone when it isn't selected.
fn pressed<K: RowKey>(
    ui: &Ui,
    id: Id,
    places: &Places<K>,
    state: &mut TreeState,
    (line, folds): (&TreeLine<K>, bool),
    response: &Response,
    out: &mut TreeOutput,
) {
    let list = places.list;
    let name = line.id.name();
    let row = || name.to_string();
    let modifiers = ui.input(|input| input.modifiers);
    let pressed = response.clicked()
        || response.secondary_clicked()
        || response.middle_clicked()
        || response.drag_started();
    if pressed {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    if response.middle_clicked() && !line.folder {
        out.apart = vec![row()];
        return;
    }
    if response.double_clicked() {
        out.activated = state.selected.clone();
        return;
    }
    if response.clicked() {
        let picked = picked(list, state, &name, modifiers);
        let is_alone = !modifiers.shift && !modifiers.command;
        if folds && modifiers.is_none() {
            out.opened.push((row(), !line.open));
        } else if is_alone && !line.folder {
            out.clicked = Some(row());
        }
        changed(state, picked, &name, !modifiers.shift, out);
    }
    if response.secondary_clicked() && !holds(&state.selected, &name) {
        changed(state, vec![row()], &name, true, out);
    }
    if response.drag_started() {
        if !holds(&state.selected, &name) {
            changed(state, vec![row()], &name, true, out);
        }
        state.drag = Some(Drag {
            rows: state.selected.clone(),
            cancelled: false,
            resting: None,
        });
    }
}

/// What a click on `id` with `modifiers` selects.
fn picked<K: RowKey>(
    list: &TreeList<K>,
    state: &TreeState,
    id: &str,
    modifiers: Modifiers,
) -> Vec<String> {
    if modifiers.shift
        && let Some(from) = state.anchor.as_deref().and_then(|from| list.index_of(from))
        && let Some(to) = list.index_of(id)
    {
        let (low, high) = (from.min(to), from.max(to));
        return list.lines()[low..=high]
            .iter()
            .map(|line| line.id.name().into_owned())
            .collect();
    }
    if modifiers.command {
        let mut selected = state.selected.clone();
        match selected.iter().position(|held| held == id) {
            Some(at) => {
                selected.remove(at);
            }
            None => selected.push(id.to_owned()),
        }
        return selected;
    }
    vec![id.to_owned()]
}

/// Makes `selected` the selection, the keys moving from `cursor` and a range picked from it next
/// when `anchored`.
fn changed(
    state: &mut TreeState,
    selected: Vec<String>,
    cursor: &str,
    anchored: bool,
    out: &mut TreeOutput,
) {
    state.cursor = Some(cursor.to_owned());
    if anchored {
        state.anchor = Some(cursor.to_owned());
    }
    if selected != state.selected {
        state.selected = selected.clone();
        out.selected = Some(selected);
    }
}

/// Takes the keys while the tree has them: up and down move the selection, with shift a range,
/// with the command key where the keys move from alone; home and end, page up and down go
/// further; left closes a folder or goes up to the one holding the row, right opens a folder or
/// goes into it, and among cards both step to the one beside; the command key and space mark the
/// row the keys stand on or take it out; in a list, cancelling goes from several marked back to
/// one, as clicking it does; shift and F10 open the menu of what is marked; confirming
/// activates the selection, beside what is open with the command key.
fn keys_ui<K: RowKey>(
    ui: &Ui,
    places: &Places<K>,
    listed: bool,
    state: &mut TreeState,
    out: &mut TreeOutput,
) {
    let list = places.list;
    let named = |line: &TreeLine<K>| line.id.name().into_owned();
    let pressed: Vec<(Key, Modifiers)> = ui.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
            .collect()
    });
    let page = (state.viewport / places.height).max(1.0) as isize;
    for (key, modifiers) in pressed {
        if modifiers.alt {
            continue;
        }
        let at = state
            .cursor
            .as_deref()
            .and_then(|cursor| list.index_of(cursor));
        let last = list.len().saturating_sub(1);
        let step = |rows: isize| Some(at.map_or(0, |at| places.step(at, rows)));
        let beside = |by: isize| {
            at.filter(|at| places.cards.is_some() && !list.lines()[*at].folder)
                .map(|at| at.saturating_add_signed(by).min(last))
        };
        let to = match key {
            Key::ArrowDown => step(1),
            Key::ArrowUp => step(-1),
            Key::Home => Some(0),
            Key::End => Some(last),
            Key::PageDown => step(page),
            Key::PageUp => step(-page),
            Key::ArrowLeft => beside(-1).or_else(|| {
                let line = &list.lines()[at?];
                if line.folder && line.open {
                    out.opened.push((named(line), false));
                    None
                } else {
                    list.parent_of(&line.id.name())
                        .and_then(|parent| list.index_of(&parent.id.name()))
                }
            }),
            Key::ArrowRight => beside(1).or_else(|| {
                let at = at?;
                let line = &list.lines()[at];
                match (line.folder, line.open) {
                    (true, false) => {
                        out.opened.push((named(line), true));
                        None
                    }
                    (true, true) => list
                        .lines()
                        .get(at + 1)
                        .filter(|next| next.depth > line.depth)
                        .map(|_| at + 1),
                    _ => None,
                }
            }),
            Key::F10 if modifiers.shift => {
                // What the page does with the same key is not asked for too.
                ui.input_mut(|input| input.consume_key(Modifiers::SHIFT, Key::F10));
                if let Some(at) = at {
                    let row = named(&list.lines()[at]);
                    if !state.selected.contains(&row) {
                        changed(state, vec![row.clone()], &row, true, out);
                    }
                    state.scroll_to = Some((row.clone(), None));
                    state.key_menu = Some(KeyMenu {
                        row,
                        stage: KeyMenuStage::Asked,
                    });
                }
                None
            }
            Key::Space if modifiers.command => {
                if let Some(at) = at {
                    let id = named(&list.lines()[at]);
                    let marked = picked(list, state, &id, Modifiers::COMMAND);
                    changed(state, marked, &id, true, out);
                }
                None
            }
            key if listed && key == keys::CANCEL.logical_key => {
                if state.selected.len() > 1 {
                    ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
                    let kept = state
                        .cursor
                        .clone()
                        .filter(|cursor| list.get(cursor).is_some_and(|line| !line.folder))
                        .or_else(|| state.selected.first().cloned());
                    if let Some(row) = kept {
                        changed(state, vec![row.clone()], &row, true, out);
                        out.clicked = Some(row);
                    }
                }
                None
            }
            key if key == keys::CONFIRM.logical_key => {
                if modifiers.matches_exact(keys::CONFIRM.modifiers) {
                    out.activated = state.selected.clone();
                } else if modifiers.command && !modifiers.shift {
                    out.apart = state.selected.clone();
                }
                None
            }
            _ => None,
        };
        let Some(line) = to.and_then(|to| list.lines().get(to)) else {
            continue;
        };
        let row = named(line);
        if modifiers.shift {
            let mut range = picked(list, state, &row, Modifiers::SHIFT);
            if listed && range.len() > 1 {
                range.retain(|id| list.get(id).is_some_and(|line| !line.folder));
            }
            changed(state, range, &row, false, out);
        } else if modifiers.command {
            state.cursor = Some(row.clone());
        } else {
            changed(state, vec![row.clone()], &row, true, out);
        }
        state.scroll_to = Some((row, None));
    }
}

/// Draws the menu the keys opened on the row of `response`, beside the row, and takes the keys to
/// its first entry; once it closes they return to the tree, unless they went elsewhere.
fn key_menu(
    ui: &Ui,
    id: Id,
    state: &mut TreeState,
    response: &Response,
    menu: &mut impl FnMut(&mut Ui, &[String]),
) {
    let Some(opened) = &mut state.key_menu else {
        return;
    };
    let popup = egui::Popup::default_response_id(response);
    if opened.stage != KeyMenuStage::Asked && !egui::Popup::is_id_open(ui.ctx(), popup) {
        match keys::focused(ui.ctx()) {
            // An entry keeps the keys for a frame after its menu is gone.
            Some(entry) if entry.layer_id.id == popup => return,
            Some(_) => {}
            None => ui.memory_mut(|memory| memory.request_focus(id)),
        }
        state.key_menu = None;
        return;
    }
    let open = (opened.stage == KeyMenuStage::Asked).then_some(SetOpenCommand::Bool(true));
    let entered = egui::Popup::menu(response).open_memory(open).show(|ui| {
        let first = ui.next_auto_id();
        menu(ui, &state.selected);
        // An entry takes the keys only once the menu, sized unseen at first, shows.
        if opened.stage != KeyMenuStage::Entered {
            ui.memory_mut(|memory| memory.request_focus(first));
        }
        ui.is_visible()
    });
    opened.stage = match entered {
        Some(shown) if shown.inner => KeyMenuStage::Entered,
        _ => {
            ui.ctx().request_repaint();
            KeyMenuStage::Opened
        }
    };
}

/// Follows a drag: where the rows would land under the pointer, a closed folder opening once the
/// drag rests on it, and the drop once the pointer lets go; cancelling calls the drag off.
fn dragged<K: RowKey>(ui: &Ui, list: &TreeList<K>, state: &mut TreeState, out: &mut TreeOutput) {
    let Some(drag) = state.drag.as_mut() else {
        return;
    };
    let (pointer, released, cancel, now) = ui.input(|input| {
        (
            input.pointer.latest_pos(),
            input.pointer.any_released(),
            keys::pressed(input, keys::CANCEL),
            input.time,
        )
    });
    drag.cancelled |= cancel;
    let spot = pointer
        .filter(|pointer| out.rect.contains(*pointer))
        .map(|pointer| spot_at(list, &out.rows, pointer));
    if !drag.cancelled {
        match &spot {
            Some(spot) => out.dragging = Some((drag.rows.clone(), spot.clone())),
            None => out.dragged_out = Some(drag.rows.clone()),
        }
        ui.ctx().request_repaint();
    }
    let resting_on = match &spot {
        Some(DropSpot::Into(folder)) if list.get(folder).is_some_and(|line| !line.open) => {
            Some(folder.clone())
        }
        _ => None,
    };
    match (&drag.resting, resting_on) {
        (Some((held, since)), Some(on)) if *held == on => {
            if now - since >= RESTING_OPENS {
                out.opened.push((on, true));
                drag.resting = None;
            }
        }
        (_, on) => drag.resting = on.map(|on| (on, now)),
    }
    if released {
        let drag = state.drag.take().expect("a drag being followed");
        if !drag.cancelled
            && let Some(spot) = spot
        {
            out.dropped = Some((drag.rows, spot));
        }
    }
}

/// Where rows dropped at `pointer` land: before a row in its top quarter (half, for a row that
/// isn't a folder), after it in its bottom one, into a folder between, and below every row in the
/// room past them.
fn spot_at<K: RowKey>(list: &TreeList<K>, rows: &[(String, Rect)], pointer: Pos2) -> DropSpot {
    let Some((id, rect)) = rows
        .iter()
        .find(|(_, rect)| rect.y_range().contains(pointer.y) && rect.x_range().contains(pointer.x))
    else {
        return DropSpot::End;
    };
    let share = (pointer.y - rect.top()) / rect.height().max(1.0);
    let folder = list.get(id).is_some_and(|line| line.folder);
    match (folder, share) {
        (true, share) if share < 0.25 => DropSpot::Before(id.clone()),
        (true, share) if share > 0.75 => DropSpot::After(id.clone()),
        (true, _) => DropSpot::Into(id.clone()),
        (false, share) if share < 0.5 => DropSpot::Before(id.clone()),
        (false, _) => DropSpot::After(id.clone()),
    }
}

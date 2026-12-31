use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::time::Instant;
use ui::chip;
use ui::controls;
use ui::drag;
use ui::egui;
use ui::ink;
use ui::theme;

use ui::egui::{
    Align, Align2, Color32, FontId, Id, Layout, Pos2, Rangef, Rect, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2,
};
use ui::face::TextRole;
use ui::glyph::Mark;
use ui::tree::{
    self as rows, DropSpot, ListCards, ListLook, RowKey, TreeLine, TreeList, VirtualTree,
};

use crate::icons::{self, IconTone, KindIcon, PictureTexture};
use crate::keymap::EditorKey;
use crate::picker::Dragged;
use crate::shown::{self, ShownRow, ShownTree};

/// What a tree lists and what may be done to its rows. The game folder and a scene each implement
/// it; the tree brings the behaviour, the keys and the looks once.
pub trait TreeSource {
    type Action;
    type Row: RowKey;
    fn look(&self) -> TreeLook {
        TreeLook::Rows
    }
    /// What the rows listed are found from: while it stays the same, `children` and `is_folder`
    /// answer the same, so the tree keeps its rows rather than walk the source again.
    fn listing(&self) -> u64;
    /// The rows inside the folder `id` as they are shown, in order; the top of the tree is "".
    fn children(&self, id: &str) -> Vec<Self::Row>;
    /// The folder holding `id`, "" at the top.
    fn parent(&self, id: &str) -> String;
    fn is_folder(&self, id: &Self::Row) -> bool;
    fn row(&self, id: &str) -> TreeRow;
    /// The menu on `ids`, or on empty space when there are none; the action picked.
    fn menu(&self, ui: &mut Ui, ids: &[String]) -> Option<Self::Action>;
    /// What dropping `dragged` at `drop` does, or why it is refused.
    fn drop_tip(&self, dragged: &[String], drop: &TreeDrop) -> Result<String, String>;
    /// Whether rows keep an order of their own, so a drop may land between two of them.
    fn ordered(&self) -> bool;
    /// Whether a click on a folder's row opens or closes it, besides its caret.
    fn click_folds(&self) -> bool {
        true
    }
    /// Whether the rows shown are narrowed to what matches, every folder opening on what it holds.
    fn narrowed(&self) -> bool;
    /// What the pointer carries out of the tree when `ids` are dragged out of it.
    fn carried(&self, ids: &[String]) -> Option<Dragged>;
    /// What letting go of `carried`, brought from elsewhere, on the row of `id` does, or why it is
    /// refused: none where the rows take no such thing.
    fn takes(&self, _carried: &Dragged, _id: &str) -> Option<Result<String, String>> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeLook {
    /// Folders in folders, a small icon before each row.
    Rows,
    /// Groups of things under headings, each thing with its picture: a row each, or as cards in
    /// `columns` where given.
    List {
        columns: Option<usize>,
        /// Whether a line under each name says what the thing is.
        told: bool,
    },
}

/// How one row reads.
#[derive(Clone, Debug, Default)]
pub struct TreeRow {
    pub folder: bool,
    /// The row's icon; a folder without one shows as a folder.
    pub icon: Option<KindIcon>,
    /// A picture of what the row holds, drawn in place of its icon.
    pub preview: Option<PictureTexture>,
    pub name: String,
    /// Read after the name in its own colour, such as a content file's type.
    pub suffix: Option<(String, Color32)>,
    /// A mark after the name in its own colour, such as the clock of what follows the hour.
    pub mark: Option<(Mark, Color32)>,
    /// A line under the name that says what the thing is.
    pub under: Option<String>,
    /// Read at the right end, such as a folder's count.
    pub detail: String,
    /// How many things a group shows.
    pub count: Option<usize>,
    /// Greyed: a folder only shown for what it holds, or a row that isn't there yet.
    pub dim: bool,
    /// What is wrong with the row, or with something inside a folder.
    pub problem: Option<String>,
    /// Why the row can't move, when it can't.
    pub locked: Option<String>,
    /// What assistive tech reads for the row, when more than its name.
    pub spoken: Option<String>,
    /// The row's eye, when it has one: it stands while the row is pointed at, marked or hidden.
    pub eye: Option<Eye>,
    /// A closed folder with something selected inside.
    pub holds_selected: bool,
    /// The part of the name a search matched.
    pub matched: Option<Range<usize>>,
    /// Said when the pointer rests on the row, after its problem.
    pub tip: Option<String>,
}

impl TreeRow {
    /// The words for the signs the row bears.
    fn signs(&self) -> Vec<&'static str> {
        [
            self.hidden().then_some("hidden"),
            self.mark.map(|(mark, _)| mark.word()),
            self.problem.is_some().then_some("problem"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn hidden(&self) -> bool {
        self.eye.is_some_and(|eye| eye.hidden != ToggleState::Off)
    }
}

/// A row's eye: open, closed on the row, or closed by a folder above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Eye {
    pub hidden: ToggleState,
    /// Shown but not pressable; the row's tip says why.
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToggleState {
    #[default]
    Off,
    Own,
    Inherited,
}

/// Where dragged rows land: in `folder`, at `at` among what it holds. `onto` is the row that
/// isn't a folder the pointer rests on the middle of, which a source may refuse to drop onto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeDrop {
    pub folder: String,
    pub at: DropAt,
    pub onto: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropAt {
    First,
    End,
    Before(String),
    After(String),
}

/// A tree's own state between frames: what is selected and open, the rows it lists, and what it
/// was asked to do.
pub struct TreeState<Row> {
    rows: rows::TreeState,
    /// The folders closed while the rows are narrowed, as narrowing opens every folder on what it
    /// holds; kept apart so a search never closes a folder.
    narrowed_closed: HashSet<String>,
    /// Folders asked to open or close, done on the next frame.
    asked_open: Vec<(String, bool)>,
    reveal: Option<Reveal>,
    renaming: Option<Renaming>,
    flash: Option<(String, f64)>,
    listed: Option<Listed<Row>>,
}

/// A row to reveal. A row asked for before the source lists it, as one just renamed, is waited
/// for through the next change of what the source lists, and forgotten if it isn't there then.
struct Reveal {
    ids: Vec<String>,
    flash: bool,
    missing_from: Option<u64>,
}

struct Renaming {
    id: String,
    text: String,
    focused: bool,
}

/// The rows a tree lists, and what they were found from.
struct Listed<Row> {
    listing: u64,
    narrowed: bool,
    open: BTreeSet<String>,
    narrowed_closed: HashSet<String>,
    list: TreeList<Row>,
}

impl<Row> Default for TreeState<Row> {
    fn default() -> TreeState<Row> {
        TreeState {
            rows: rows::TreeState::default(),
            narrowed_closed: HashSet::new(),
            asked_open: Vec::new(),
            reveal: None,
            renaming: None,
            flash: None,
            listed: None,
        }
    }
}

impl<Row: RowKey> TreeState<Row> {
    pub fn selected(&self) -> &[String] {
        self.rows.selected()
    }

    pub fn select(&mut self, ids: Vec<String>) {
        self.rows.select(ids);
    }

    /// Opens the folders above `id`, selects it, scrolls it into view and flashes it.
    pub fn reveal(&mut self, id: &str) {
        self.reveal_all(&[id.to_owned()]);
    }

    /// Reveals every row of `ids`, coming to the first of them.
    pub fn reveal_all(&mut self, ids: &[String]) {
        self.reveal = Some(Reveal {
            ids: ids.to_vec(),
            flash: true,
            missing_from: None,
        });
    }

    /// Reveals every row of `ids` without a flash, as what the page in front is about.
    pub fn show(&mut self, ids: &[String]) {
        self.reveal = Some(Reveal {
            ids: ids.to_vec(),
            flash: false,
            missing_from: None,
        });
    }

    /// Puts `name` in an edit box on `id`'s row, ready to type over.
    pub fn begin_rename(&mut self, id: &str, name: &str) {
        self.reveal(id);
        self.renaming = Some(Renaming {
            id: id.to_owned(),
            text: name.to_owned(),
            focused: false,
        });
    }

    pub fn renaming(&self) -> Option<&str> {
        self.renaming.as_ref().map(|renaming| renaming.id.as_str())
    }

    /// Has every row it keeps by its id go where `follow` has it, for rows whose ids now name other
    /// things, letting go of those that are gone.
    pub fn follow(&mut self, follow: &dyn Fn(&str) -> Option<String>) {
        self.rows.follow(follow);
        self.narrowed_closed = (self.narrowed_closed.iter())
            .filter_map(|row| follow(row))
            .collect();
        self.asked_open = (self.asked_open.drain(..))
            .filter_map(|(row, open)| Some((follow(&row)?, open)))
            .collect();
        self.renaming = (self.renaming.take()).and_then(|renaming| {
            Some(Renaming {
                id: follow(&renaming.id)?,
                ..renaming
            })
        });
        if let Some(reveal) = &mut self.reveal {
            reveal.ids = reveal.ids.iter().filter_map(|row| follow(row)).collect();
        }
        self.reveal.take_if(|reveal| reveal.ids.is_empty());
        self.flash = (self.flash.take()).and_then(|(row, at)| Some((follow(&row)?, at)));
    }

    /// Opens or closes every folder among `ids`.
    pub fn set_open(&mut self, ids: impl IntoIterator<Item = String>, open: bool) {
        self.asked_open.extend(ids.into_iter().map(|id| (id, open)));
    }
}

/// What the user did to the tree this frame.
pub struct TreeResponse<A> {
    /// The selection, when the user changed it.
    pub selected: Option<Vec<String>>,
    /// The row clicked to be picked alone, when it isn't a folder.
    pub clicked: Option<String>,
    /// Rows opened with Enter or a double click.
    pub activated: Vec<String>,
    /// Rows asked to open beside what is open.
    pub apart: Vec<String>,
    pub action: Option<A>,
    pub dropped: Option<(Vec<String>, TreeDrop)>,
    /// What was brought from elsewhere and let go of on a row that takes it, with that row.
    pub taken: Option<(Dragged, String)>,
    /// A row renamed in place, with the name typed.
    pub renamed: Option<(String, String)>,
    /// The row whose eye was pressed.
    pub toggled: Option<String>,
    /// Whether the keys go to the tree.
    pub focused: bool,
    /// The row under the pointer.
    pub hovered: Option<String>,
}

/// Draws the tree of `source`, filling the room left. `open` holds the folders open while
/// nothing narrows the rows, kept by the caller; it answers whether that changed.
pub fn show<S: TreeSource>(
    ui: &mut Ui,
    name: &'static str,
    id: Id,
    state: &mut TreeState<S::Row>,
    source: &S,
    open: &mut BTreeSet<String>,
) -> (TreeResponse<S::Action>, bool) {
    let started = Instant::now();
    let narrowed = source.narrowed();
    let TreeState {
        rows,
        narrowed_closed,
        asked_open,
        reveal,
        renaming,
        flash,
        listed,
    } = state;
    let mut changed = false;
    for (folder, now_open) in asked_open.drain(..) {
        changed |= set_open(open, narrowed_closed, folder, now_open);
    }
    let now = ui.input(|i| i.time);
    if let Some(target) = reveal {
        for id in &target.ids {
            let mut parent = source.parent(id);
            while !parent.is_empty() {
                let above = source.parent(&parent);
                changed |= set_open(open, narrowed_closed, parent, true);
                parent = above;
            }
        }
    }
    let listing = source.listing();
    let kept = listed.take().filter(|listed| {
        listed.listing == listing
            && listed.narrowed == narrowed
            && if narrowed {
                listed.narrowed_closed == *narrowed_closed
            } else {
                listed.open == *open
            }
    });
    let list = &listed
        .insert(kept.unwrap_or_else(|| Listed {
            listing,
            narrowed,
            open: open.clone(),
            narrowed_closed: narrowed_closed.clone(),
            list: lines_of(source, &|folder| {
                if narrowed {
                    !narrowed_closed.contains(folder)
                } else {
                    open.contains(folder)
                }
            }),
        }))
        .list;
    if let Some(target) = reveal.take() {
        let listed = |id: &&String| list.index_of(id).is_some();
        let there: Vec<String> = target.ids.iter().filter(listed).cloned().collect();
        if let Some(first) = there.first().cloned() {
            rows.select(there);
            rows.scroll_to(&first);
            if target.flash && ui.style().animation_time > 0.0 {
                *flash = Some((first, now));
            }
        } else if target.missing_from.is_none_or(|missing| missing == listing) {
            *reveal = Some(Reveal {
                missing_from: Some(listing),
                ..target
            });
        }
    }

    let mut cx = RowsCx {
        renaming,
        renamed: None,
        toggled: None,
        marked: rows.selected().to_vec(),
    };
    let mut picked = None;
    let look = source.look();
    let tree = VirtualTree::new(id, list).indent(INDENT);
    let tree = if source.click_folds() {
        tree
    } else {
        tree.caret_folds()
    };
    let tree = match look {
        TreeLook::Rows => tree.row_height(ROW).empty_room(EMPTY_ROWS),
        TreeLook::List { columns, told } => tree
            .row_height(if told { TOLD_ROW } else { LIST_ROW })
            .empty_room(1)
            .as_list(ListLook {
                inset: LIST_INSET,
                cards: columns.map(|columns| ListCards {
                    columns,
                    height: CARD_HEIGHT,
                }),
            }),
    };
    let said = tree.show(
        ui,
        rows,
        |ui, line| row_ui(ui, &mut cx, source, line, look),
        |ui, ids| {
            if let Some(action) = source.menu(ui, ids) {
                picked = Some(action);
            }
        },
    );
    let RowsCx {
        renamed, toggled, ..
    } = cx;
    let drawn: Vec<DrawnRow> = said
        .rows
        .iter()
        .filter_map(|(row, rect)| {
            let line = list.get(row)?;
            Some(DrawnRow {
                id: row.clone(),
                folder: line.folder,
                open: line.open,
                y: rect.y_range(),
                left: rect.left() + tree.content_left(line) + ICON + ICON_GAP,
            })
        })
        .collect();
    let mut out = TreeResponse {
        selected: said.selected,
        clicked: said.clicked,
        activated: said.activated,
        apart: said.apart,
        action: picked,
        dropped: None,
        taken: None,
        renamed: None,
        toggled,
        focused: said.focused,
        hovered: said.hovered,
    };
    match renamed {
        Some(RenameEnd::Typed(row, text)) => {
            out.renamed = Some((row, text));
            *renaming = None;
            // The keys were in the name's box: they stay with the tree it stood in.
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        Some(RenameEnd::Left) => *renaming = None,
        None => {}
    }
    for (folder, now_open) in said.opened {
        changed |= set_open(open, narrowed_closed, folder, now_open);
    }
    let painter = ui.painter_at(said.rect);
    if let Some((flashed, since)) = flash.clone() {
        let fade = 1.0 - ((now - since) / FLASH) as f32;
        match drawn.iter().find(|row| row.id == flashed) {
            Some(row) if fade > 0.0 => {
                painter.rect_filled(
                    row.rect(&said.rect),
                    3.0,
                    ink::wash(theme::DROP, fade * 0.35),
                );
                ui.ctx().request_repaint();
            }
            _ if fade <= 0.0 => *flash = None,
            _ => {}
        }
    }
    let pointer = ui.input(|i| i.pointer.latest_pos()).unwrap_or_default();
    if let Some((dragged, spot)) = &said.dragging {
        let drop = drop_of(source, &drawn, pointer, spot);
        match source.drop_tip(dragged, &drop) {
            Ok(tip) => {
                mark_drop(&painter, source, &drawn, &said.rect, &drop);
                drag_tip(ui, pointer, &tip, theme::TEXT);
            }
            Err(refusal) => {
                if let Some(row) = drawn.iter().find(|row| row.contains(pointer)) {
                    painter.rect_stroke(
                        row.rect(&said.rect),
                        3.0,
                        Stroke::new(1.5, theme::BLOCKED),
                        StrokeKind::Inside,
                    );
                }
                drag_tip(ui, pointer, &refusal, theme::BLOCKED);
            }
        }
    }
    if let Some(dragged) = &said.dragged_out
        && let Some(carried) = source.carried(dragged)
    {
        drag_tip(ui, pointer, &carried.label(), theme::TEXT);
        drag::carry(ui.ctx(), carried);
    }
    if let Some((dragged, spot)) = said.dropped {
        let drop = drop_of(source, &drawn, pointer, &spot);
        if source.drop_tip(&dragged, &drop).is_ok() {
            out.dropped = Some((dragged, drop));
        }
    }
    let brought = drag::carried::<Dragged>(ui.ctx()).filter(|_| said.dragging.is_none());
    let onto = drawn.iter().find(|row| row.contains(pointer));
    if let Some(brought) = brought.filter(|_| ui.rect_contains_pointer(said.rect))
        && let Some(row) = onto
        && let Some(takes) = source.takes(&brought, &row.id)
    {
        let (edge, tip, ink) = match &takes {
            Ok(tip) => (theme::DROP, tip, theme::TEXT),
            Err(refusal) => (theme::BLOCKED, refusal, theme::BLOCKED),
        };
        let edge = Stroke::new(1.5, edge);
        painter.rect_stroke(row.rect(&said.rect), 3.0, edge, StrokeKind::Inside);
        drag_tip(ui, pointer, tip, ink);
        if takes.is_ok() && ui.input(|input| input.pointer.any_released()) {
            out.taken = Some((brought, row.id.clone()));
        }
    }
    let probed = shown::probed(ui.ctx());
    let rows_shown = drawn
        .iter()
        .map(|row| {
            let read = if probed {
                source.row(&row.id)
            } else {
                TreeRow::default()
            };
            ShownRow {
                id: row.id.clone(),
                count: read.count,
                marks: read.signs(),
                hidden: read.hidden(),
                name: read.name,
                detail: read.detail,
                rect: row.rect(&said.rect),
                folder: row.folder,
                open: row.open,
            }
        })
        .collect();
    shown::tree(
        ui.ctx(),
        ShownTree {
            name,
            rect: said.rect,
            rows: rows_shown,
            selected: rows.selected().to_vec(),
            cursor: said.cursor.filter(|_| said.focused),
        },
        started.elapsed(),
    );
    (out, changed)
}

const ROW: f32 = 22.0;
/// The rows' worth of room a tree keeps below its last row, so its menu of empty space, where
/// top-level files are made, stays in reach however long the tree grows.
const EMPTY_ROWS: usize = 3;
const INDENT: f32 = 14.0;
const LIST_ROW: f32 = 30.0;
const TOLD_ROW: f32 = 44.0;
const LIST_INSET: f32 = 8.0;
const LIST_PICTURE: f32 = 24.0;
/// How tall a card of a list is: its picture, and its name under it.
const CARD_HEIGHT: f32 = 118.0;
const CARD_PICTURE: f32 = 88.0;
const FLASH: f64 = 0.9;
const MARK: f32 = 14.0;
const ICON: f32 = 15.0;
const ICON_GAP: f32 = 2.0;
const TOGGLE: f32 = 17.0;
const TOGGLE_GLYPH: f32 = 14.0;
/// The gap between a row's name and the mark after it.
const AFTER_NAME: f32 = 4.0;

/// Opens or closes `folder`, both while the rows are narrowed and while they aren't: whether the
/// folders open while they aren't changed.
fn set_open(
    open: &mut BTreeSet<String>,
    narrowed_closed: &mut HashSet<String>,
    folder: String,
    now_open: bool,
) -> bool {
    if now_open {
        narrowed_closed.remove(&folder);
        open.insert(folder)
    } else {
        narrowed_closed.insert(folder.clone());
        open.remove(&folder)
    }
}

/// The rows `source` lists, each folder open by `is_open` followed by what it holds.
fn lines_of<S: TreeSource>(source: &S, is_open: &dyn Fn(&str) -> bool) -> TreeList<S::Row> {
    let mut lines = Vec::new();
    let mut pending: Vec<(S::Row, usize)> = source
        .children("")
        .into_iter()
        .rev()
        .map(|child| (child, 0))
        .collect();
    while let Some((id, depth)) = pending.pop() {
        let folder = source.is_folder(&id);
        let open = folder && is_open(&id.name());
        if open {
            pending.extend(
                source
                    .children(&id.name())
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
        lines.push(TreeLine {
            id,
            depth,
            folder,
            open,
        });
    }
    TreeList::new(lines)
}

/// A row as it was drawn this frame.
struct DrawnRow {
    id: String,
    folder: bool,
    open: bool,
    y: Rangef,
    /// Where the row's name starts.
    left: f32,
}

impl DrawnRow {
    fn rect(&self, tree: &Rect) -> Rect {
        Rect::from_x_y_ranges(tree.x_range(), self.y)
    }

    fn contains(&self, pointer: Pos2) -> bool {
        self.y.contains(pointer.y)
    }
}

enum RenameEnd {
    Typed(String, String),
    Left,
}

struct RowsCx<'a> {
    renaming: &'a mut Option<Renaming>,
    renamed: Option<RenameEnd>,
    toggled: Option<String>,
    marked: Vec<String>,
}

/// Draws `line`'s row as `source` says it reads: its icon, then its name and marks.
fn row_ui<S: TreeSource>(
    ui: &mut Ui,
    cx: &mut RowsCx,
    source: &S,
    line: &TreeLine<S::Row>,
    look: TreeLook,
) {
    let id = &*line.id.name();
    let row = source.row(id);
    match look {
        TreeLook::Rows => {}
        TreeLook::List { .. } if line.folder => return heading_ui(ui, cx, (id, line.open), &row),
        TreeLook::List {
            columns: Some(_), ..
        } => return card_ui(ui, cx, id, &row),
        TreeLook::List { columns: None, .. } => {
            let size = Vec2::new(LIST_PICTURE, ui.available_height());
            let (picture, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            paint_picture(ui, picture, LIST_PICTURE, &row);
            ui.add_space(4.0);
            row_label(ui, cx, id, &row, NameInk::list(&row));
            return;
        }
    }
    let (icon, _) =
        ui.allocate_exact_size(Vec2::new(ICON, ui.available_height()), egui::Sense::hover());
    row_icon(ui, icon, &row, line.open);
    let rest = Rect::from_min_max(
        egui::pos2(ui.cursor().min.x, ui.max_rect().top()),
        ui.max_rect().max,
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rest)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| row_label(ui, cx, id, &row, NameInk::tree(&row, line.open)),
    );
}

/// A group's heading in a list: its name in small capitals, and at the right how many it holds.
fn heading_ui(ui: &mut Ui, cx: &mut RowsCx, (id, open): (&str, bool), row: &TreeRow) {
    let ink = NameInk {
        role: TextRole::Section,
        color: ink::RUBRIC,
        inside: !open,
    };
    row_label(ui, cx, id, row, ink);
}

/// A thing of a list as a card: its picture over its name.
fn card_ui(ui: &mut Ui, cx: &mut RowsCx, id: &str, row: &TreeRow) {
    let room = ui.max_rect();
    let left = room.left() - LIST_INSET;
    let picture = Rect::from_min_max(
        Pos2::new(left, room.top() + 4.0),
        Pos2::new(room.right(), room.top() + CARD_PICTURE),
    );
    paint_picture(ui, picture, CARD_PICTURE - 12.0, row);
    let name = Rect::from_min_max(
        Pos2::new(left + 6.0, picture.bottom()),
        Pos2::new(room.right() - 2.0, room.bottom()),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(name)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| row_label(ui, cx, id, row, NameInk::list(row)),
    );
}

fn paint_picture(ui: &Ui, room: Rect, side: f32, row: &TreeRow) {
    let tone = if row.dim {
        IconTone::Dim
    } else {
        IconTone::Normal
    };
    let rect = Rect::from_center_size(room.center(), Vec2::splat(side.min(room.width())));
    match (row.preview, row.icon) {
        (Some(preview), _) => preview.paint(ui.painter(), rect),
        (None, Some(icon)) => {
            let side = rect.width().min(LIST_PICTURE.max(side / 2.0)) * 0.75;
            let within = Rect::from_center_size(rect.center(), Vec2::splat(side));
            icon.paint(ui.painter(), within, tone);
        }
        (None, None) => {}
    }
}

/// How a row's name is lettered, and whether what is inside the row speaks through it.
#[derive(Clone, Copy)]
struct NameInk {
    role: TextRole,
    color: Color32,
    inside: bool,
}

impl NameInk {
    fn tree(row: &TreeRow, open: bool) -> NameInk {
        NameInk {
            inside: !row.folder || !open,
            ..NameInk::list(row)
        }
    }

    fn list(row: &TreeRow) -> NameInk {
        NameInk {
            role: TextRole::Body,
            color: if row.dim { theme::FAINT } else { theme::TEXT },
            inside: true,
        }
    }
}

fn row_icon(ui: &Ui, room: Rect, row: &TreeRow, open: bool) {
    let center = room.center();
    let icon = row.icon.or_else(|| {
        let mark = if open { Mark::FolderOpen } else { Mark::Folder };
        row.folder.then(|| KindIcon::from(mark))
    });
    if let Some(icon) = icon {
        let tone = if row.dim {
            IconTone::Dim
        } else {
            IconTone::Normal
        };
        let rect = Rect::from_center_size(center, Vec2::splat(ICON));
        icons::paint_file(ui.painter(), rect, row.preview, icon, tone);
    }
}

fn row_label(ui: &mut Ui, cx: &mut RowsCx, id: &str, row: &TreeRow, ink: NameInk) {
    let rect = ui.max_rect();
    ui.add_space(ICON_GAP);
    let mut right = rect.right() - 6.0;
    if let Some(eye) = row.eye {
        right = row_eye(ui, cx, id, row, eye, right);
    }
    let marks = row_marks(row, ink.inside);
    let left = ui.cursor().min.x;
    let detail = (!row.detail.is_empty()).then(|| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            row.detail.clone(),
            FontId::proportional(12.0),
            theme::FAINT,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left) / 2.0);
        ui.painter().layout_job(job)
    });
    let marked = MARK * marks.len() as f32;
    let detailed = detail.as_ref().map_or(0.0, |detail| detail.size().x + 6.0);
    let width = (right - left - marked - detailed - 4.0).max(0.0);
    let mut x = right;
    for (index, mark) in marks.iter().enumerate() {
        let at = egui::pos2(x - MARK / 2.0, rect.center().y);
        let painted = Rect::from_center_size(at, Vec2::splat(10.0));
        mark.mark.paint(ui.painter(), painted, mark.color);
        ui.interact(
            Rect::from_center_size(at, Vec2::splat(MARK)),
            ui.id().with(("tree mark", id, index)),
            egui::Sense::hover(),
        )
        .on_hover_text(&mark.tip);
        x -= MARK;
    }
    if let Some(detail) = detail {
        let at = egui::pos2(right - marked - 2.0, rect.center().y);
        ui.painter().galley(
            Align2::RIGHT_CENTER.anchor_size(at, detail.size()).min,
            detail,
            theme::FAINT,
        );
    }
    match cx.renaming.as_mut().filter(|renaming| renaming.id == id) {
        Some(renaming) => {
            if let Some(end) = rename_box(ui, renaming, width) {
                cx.renamed = Some(end);
            }
        }
        None => name_label(ui, row, width, ink),
    }
}

fn name_label(ui: &mut Ui, row: &TreeRow, width: f32, ink: NameInk) {
    let mut job = egui::text::LayoutJob::default();
    let plain = ink.role.format(ink.color);
    match row
        .matched
        .clone()
        .filter(|range| row.name.get(range.clone()).is_some())
    {
        Some(range) => {
            job.append(&row.name[..range.start], 0.0, plain.clone());
            job.append(
                &row.name[range.clone()],
                0.0,
                egui::TextFormat {
                    background: ink::wash(theme::WARN, 0.27),
                    ..plain.clone()
                },
            );
            job.append(&row.name[range.end..], 0.0, plain);
        }
        None => job.append(&row.name, 0.0, plain),
    }
    if let Some((suffix, color)) = &row.suffix {
        let color = if row.dim { theme::FAINT } else { *color };
        job.append(
            suffix,
            0.0,
            egui::TextFormat::simple(FontId::monospace(13.0), color),
        );
    }
    let spoken = row.spoken.clone().unwrap_or_else(|| row.name.clone());
    let after = row.mark.map_or(0.0, |_| MARK + AFTER_NAME);
    let room = Vec2::new((width - after).max(0.0), ui.available_height());
    let response = ui
        .allocate_ui(room, |ui| {
            let name = egui::Label::new(job).selectable(false).truncate();
            let Some(under) = &row.under else {
                return ui.add(name);
            };
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(3.0);
                let name = ui.add(name);
                let under = ui::face::small_faint(under);
                ui.add(egui::Label::new(under).selectable(false).truncate());
                name
            })
            .inner
        })
        .inner;
    if let Some((mark, color)) = row.mark {
        let at = egui::pos2(
            response.rect.right() + AFTER_NAME + MARK / 2.0,
            response.rect.center().y,
        );
        mark.paint(
            ui.painter(),
            Rect::from_center_size(at, Vec2::splat(12.0)),
            color,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    let tip: Vec<&str> = [row.problem.as_deref(), row.tip.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !tip.is_empty() {
        response.on_hover_text(tip.join("\n\n"));
    }
}

/// Draws `renaming`'s edit box: how the renaming ended, once it has.
fn rename_box(ui: &mut Ui, renaming: &mut Renaming, width: f32) -> Option<RenameEnd> {
    let edit_id = Id::new(("tree rename", &renaming.id));
    let response = ui.add(
        egui::TextEdit::singleline(&mut renaming.text)
            .id(edit_id)
            .font(FontId::monospace(13.0))
            .desired_width(width)
            .margin(egui::Margin::symmetric(2, 0)),
    );
    if response.has_focus() {
        controls::focus_ring(ui.painter(), response.rect, 0.0);
    }
    if !renaming.focused {
        renaming.focused = true;
        response.request_focus();
        let mut edit = egui::TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(renaming.text.chars().count()),
        );
        edit.cursor.set_char_range(Some(all));
        edit.store(ui.ctx(), edit_id);
    } else if response.lost_focus() {
        let end = if ui.input(|i| EditorKey::Confirm.pressed(i)) {
            RenameEnd::Typed(renaming.id.clone(), renaming.text.trim().to_owned())
        } else {
            RenameEnd::Left
        };
        return Some(end);
    }
    None
}

/// The marks at a row's right end, rightmost first. A folder shows a problem
/// inside it only while it is closed, the rows inside showing their own while it is open.
fn row_marks(row: &TreeRow, inside: bool) -> Vec<RowMark> {
    let mut marks = Vec::new();
    if inside && let Some(problem) = &row.problem {
        marks.push(RowMark {
            mark: Mark::Warning,
            color: theme::DANGER,
            tip: problem.clone(),
        });
    }
    if inside && row.holds_selected {
        marks.push(RowMark {
            mark: Mark::Dot,
            color: theme::DANGER,
            tip: "holds what is selected".to_owned(),
        });
    }
    if let Some(reason) = &row.locked {
        marks.push(RowMark {
            mark: Mark::Lock,
            color: theme::FAINT,
            tip: format!("Stays where it is: {reason}, so it can't be renamed or moved"),
        });
    }
    marks
}

/// A mark at a row's right end, and what it says while the pointer rests on it.
struct RowMark {
    mark: Mark,
    color: Color32,
    tip: String,
}

/// Draws a row's eye at its right end while the row is pointed at, marked or hidden, and takes
/// presses on it; answers where the rest of the row ends, the same whether the eye shows.
fn row_eye(ui: &mut Ui, cx: &mut RowsCx, id: &str, row: &TreeRow, eye: Eye, right: f32) -> f32 {
    let whole = Rect::from_x_y_ranges(ui.clip_rect().x_range(), ui.max_rect().y_range());
    let left = right - TOGGLE - 4.0;
    let marked = cx.marked.iter().any(|marked| marked == id);
    if eye.hidden == ToggleState::Off && !marked && !ui.rect_contains_pointer(whole) {
        return left;
    }
    let rect = Rect::from_center_size(
        egui::pos2(right - TOGGLE / 2.0, ui.max_rect().center().y),
        Vec2::splat(TOGGLE),
    );
    let sense = if eye.disabled {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let response = ui.interact(rect, ui.id().with(("tree eye", id)), sense);
    let (mark, color) = match eye.hidden {
        ToggleState::Off if response.hovered() && !eye.disabled => (Mark::Eye, theme::MUTED),
        ToggleState::Off => (Mark::Eye, ink::wash(theme::FAINT, 0.47)),
        ToggleState::Own if !eye.disabled => (Mark::EyeSlash, theme::TEXT),
        ToggleState::Own | ToggleState::Inherited => (Mark::EyeSlash, theme::FAINT),
    };
    mark.paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(TOGGLE_GLYPH)),
        color,
    );
    if eye.hidden == ToggleState::Inherited {
        let y = rect.center().y + TOGGLE_GLYPH / 2.0 + 1.5;
        for dot in 0..3 {
            ui.painter().circle_filled(
                egui::pos2(rect.center().x - 4.0 + dot as f32 * 4.0, y),
                0.8,
                theme::FAINT,
            );
        }
    }
    let said = match eye.hidden {
        ToggleState::Own => format!("Show {}", row.name),
        ToggleState::Inherited => format!("Hide {}, now set by a folder above", row.name),
        ToggleState::Off => format!("Hide {}", row.name),
    };
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !eye.disabled, &said));
    let said = match (&row.tip, eye.disabled) {
        (Some(why), true) => why.clone(),
        _ => said,
    };
    if response.on_hover_text(&said).clicked() {
        cx.toggled = Some(id.to_owned());
    }
    left
}

/// Where `needle`, lowercased, first shows in `name`, to highlight it.
pub fn matched(name: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let start = name.to_lowercase().find(needle)?;
    Some(start..start + needle.len()).filter(|range| name.is_char_boundary(range.end))
}

/// Where a drag would land. A tree without an order of its own always drops into a folder: the
/// one under the pointer, or the one holding the row under it.
fn drop_of<S: TreeSource>(
    source: &S,
    drawn: &[DrawnRow],
    pointer: Pos2,
    spot: &DropSpot,
) -> TreeDrop {
    if source.ordered() {
        let (folder, at) = match spot {
            DropSpot::Before(id) => (source.parent(id), DropAt::Before(id.clone())),
            DropSpot::After(id) => match drawn.iter().find(|row| row.id == *id) {
                Some(row) if row.folder && row.open => (id.clone(), DropAt::First),
                _ => (source.parent(id), DropAt::After(id.clone())),
            },
            DropSpot::Into(id) => (id.clone(), DropAt::End),
            DropSpot::End => (String::new(), DropAt::End),
        };
        let onto = drawn
            .iter()
            .find(|row| !row.folder && row.contains(pointer))
            .filter(|row| {
                let band = row.y.span() / 4.0;
                pointer.y > row.y.min + band && pointer.y < row.y.max - band
            })
            .map(|row| row.id.clone());
        return TreeDrop { folder, at, onto };
    }
    let folder = match drawn.iter().find(|row| row.contains(pointer)) {
        Some(row) if row.folder => row.id.clone(),
        Some(row) => source.parent(&row.id),
        None => String::new(),
    };
    TreeDrop {
        folder,
        at: DropAt::End,
        onto: None,
    }
}

/// A drop into a folder boxes the folder and what shows inside it; one between rows is a line
/// with a dot at its depth.
fn mark_drop<S: TreeSource>(
    painter: &egui::Painter,
    source: &S,
    drawn: &[DrawnRow],
    tree: &Rect,
    drop: &TreeDrop,
) {
    let line = |id: &str, below: bool| {
        let row = drawn.iter().find(|row| row.id == id)?;
        let y = if below { row.y.max } else { row.y.min };
        Some((row.left, y))
    };
    let between = match &drop.at {
        DropAt::Before(id) => line(id, false),
        DropAt::After(id) => line(id, true),
        DropAt::First if !drop.folder.is_empty() => drawn
            .iter()
            .find(|row| source.parent(&row.id) == drop.folder)
            .map(|row| (row.left, row.y.min)),
        _ => None,
    };
    if let Some((left, y)) = between {
        let stroke = Stroke::new(2.0, theme::DROP);
        painter.line_segment(
            [egui::pos2(left, y), egui::pos2(tree.right() - 4.0, y)],
            stroke,
        );
        painter.circle_stroke(egui::pos2(left - 3.0, y), 3.0, stroke);
        return;
    }
    let inside = |id: &str| {
        drop.folder.is_empty() || id == drop.folder || id.starts_with(&format!("{}/", drop.folder))
    };
    let boxed = drawn
        .iter()
        .filter(|row| inside(&row.id))
        .map(|row| row.y)
        .reduce(|a, b| Rangef::new(a.min.min(b.min), a.max.max(b.max)));
    let y = boxed.unwrap_or(tree.y_range());
    painter.rect_stroke(
        Rect::from_x_y_ranges(tree.x_range(), y).shrink(1.0),
        3.0,
        Stroke::new(1.5, theme::DROP),
        StrokeKind::Inside,
    );
}

fn drag_tip(ui: &Ui, pointer: Pos2, text: &str, ink: Color32) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        Id::new("tree drag tip"),
    ));
    chip::floating(
        &painter,
        pointer + Vec2::new(14.0, 16.0),
        Align2::LEFT_TOP,
        text,
        theme::RAISED,
        ink,
        12.5,
    );
}

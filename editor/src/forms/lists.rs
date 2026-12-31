//! Lists of values: rows of a few plain fields, cards of larger things, and values by a name of
//! the designer's own or one another file gives.

use engine::core::content::serial::{self, TypeTag};
use engine::core::content::{AssetKind, SchemaMark, locate};
use engine::core::script::{ComesTo, written_nodes};
use serde_json::{Map, Value};
use ui::draft::{self, drafted};
use ui::egui::{self, Align, Id, Layout, Rect, Ui};
use ui::field::{self, Choice, FieldAct, FieldRow, FieldState};
use ui::fold::FoldCard;
use ui::input::InputField;
use ui::list_row::{self, ListRow, RowAct, RowMarks, RowShown, RowTable, TablePart};
use ui::menu::SteadyPopup;
use ui::{chip, controls, face, glyph, panel, theme, words};

use super::cells::{self, Cell, CellRoom};
use super::standing::{Standing, name_in, name_of_thing, worded_in};
use super::{
    FormAction, FormChange, FormCx, Holding, choices, counted, error_line, several, value, values,
};
use crate::body_names::{self, NameChoice, NameKind};
use crate::does::row::BOOSTS;
use crate::does::{BoostAmount, holds_a_formula};
use crate::expression;
use crate::keymap::EditorKey;
use crate::landing;
use crate::lists;
use crate::names::title_of_file;
use crate::picker::{self, AssetSource, PickedKey, RowSource};
use crate::project::Project;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow};
use crate::views::{class, npc, vfx};

/// What the keys or the marks of a row do to its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListEdit {
    Remove(usize),
    Copy(usize),
    /// A new one right after this one.
    Below(usize),
    Move(usize, usize),
}

impl ListEdit {
    /// Where the entry that stood at `index` stands once the edit is made: nowhere, for the one it
    /// takes off.
    pub(crate) fn lands(self, index: usize) -> Option<usize> {
        match self {
            ListEdit::Remove(gone) if index == gone => None,
            ListEdit::Remove(gone) if index > gone => Some(index - 1),
            ListEdit::Copy(over) | ListEdit::Below(over) if index > over => Some(index + 1),
            ListEdit::Move(from, to) if index == from => Some(to),
            ListEdit::Move(from, to) if (from + 1..=to).contains(&index) => Some(index - 1),
            ListEdit::Move(from, to) if (to..from).contains(&index) => Some(index + 1),
            _ => Some(index),
        }
    }

    /// Makes the edit in `list`, `fresh` making the one added: the place of the row at hand after.
    pub(crate) fn make<T: Clone>(
        self,
        list: &mut Vec<T>,
        fresh: impl FnOnce(&[T]) -> Option<T>,
    ) -> Option<usize> {
        match self {
            ListEdit::Remove(index) => {
                list.remove(index);
                (!list.is_empty()).then(|| index.min(list.len() - 1))
            }
            ListEdit::Copy(index) => {
                list.insert(index + 1, list[index].clone());
                Some(index + 1)
            }
            ListEdit::Below(index) => {
                list.insert(index + 1, fresh(list)?);
                Some(index + 1)
            }
            ListEdit::Move(from, to) => {
                let moved = list.remove(from);
                list.insert(to, moved);
                Some(to)
            }
        }
    }
}

/// What the keys do to the row at `index` of the `count` of the list `list`, which has them.
pub(crate) fn row_keys(ui: &Ui, list: Id, index: usize, count: usize) -> Option<ListEdit> {
    let step = |step: i32| {
        let to = index.checked_add_signed(step as isize)?;
        (to < count).then_some(to)
    };
    if let Some([_, down]) = ui.input_mut(|input| EditorKey::Reorder.take_arrow(input)) {
        return step(down).map(|to| ListEdit::Move(index, to));
    }
    if let Some([_, down]) = ui.input_mut(|input| EditorKey::Move.take_arrow(input)) {
        if let Some(to) = step(down) {
            list_row::focus(ui, list, to);
        }
        return None;
    }
    let pressed = |key: EditorKey| ui.input_mut(|input| key.consume(input));
    if pressed(EditorKey::Duplicate) {
        Some(ListEdit::Copy(index))
    } else if pressed(EditorKey::Delete) {
        Some(ListEdit::Remove(index))
    } else if pressed(EditorKey::Confirm) {
        Some(ListEdit::Below(index))
    } else {
        None
    }
}

/// Draws an entry of a list, which may be an edit of it.
type DrawsEntry<'d> = &'d mut dyn FnMut(&mut Ui, &mut FormCx, &mut Value, EntryAt) -> FormChange;

type DrawsBeside<'d> = &'d mut dyn FnMut(&mut Ui, &mut FormCx) -> FormChange;

/// Where an entry a view draws stands.
#[derive(Clone, Copy)]
pub(crate) struct EntryAt<'p> {
    pub path: &'p str,
    pub part: EntryPart,
}

/// What of an entry a view draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryPart {
    Whole,
    /// What stands in a line with the other entries.
    InLine,
    /// What stands under all of them, `at_hand` while the entry is the one pressed last.
    Under {
        at_hand: bool,
    },
}

/// How a view draws the entries of a list itself, in place of the form of their type.
pub(crate) struct OwnEntries<'d> {
    pub look: OwnLook,
    pub draws: DrawsEntry<'d>,
    /// What stands at the right of the button that adds one.
    pub beside_adder: Option<DrawsBeside<'d>>,
    /// Where the edit made of the list is told.
    pub edited: Option<&'d mut Option<ListEdit>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum OwnLook {
    /// On a card that folds to a line.
    Card,
    /// Side by side straight on the page, as many in a line as find room, each by the words the
    /// form's lines hold for it with `beside` as much room beside them. The last one can't be
    /// taken away.
    InLine { beside: f32 },
}

/// The entries of `list`, each of the type `item_of` describes, and the button that adds one.
pub(super) fn items(
    ui: &mut Ui,
    cx: &mut FormCx,
    list_of: &Value,
    item_of: &Value,
    list: &mut Value,
    path: &str,
) -> FormChange {
    items_as(ui, cx, (list_of, item_of), list, path, None)
}

/// The entries of `list` as [`items`] shows them, drawn as `own` says where a view draws them.
pub(super) fn items_as(
    ui: &mut Ui,
    cx: &mut FormCx,
    (list_of, item_of): (&Value, &Value),
    list: &mut Value,
    path: &str,
    mut own: Option<OwnEntries>,
) -> FormChange {
    let item = schema::resolve(cx.root, item_of);
    if own.is_none()
        && let Some(shape) = schema::all_counted_of(cx.root, list_of)
    {
        return counted::list(ui, cx, (list_of, &shape), list, path);
    }
    if !list.is_array() {
        *list = Value::Array(Vec::new());
    }
    let Some(held) = list.as_array_mut() else {
        return FormChange::default();
    };
    if let SchemaKind::Enum(_) = schema::kind(cx.root, item) {
        return listed_words(ui, cx, item, held, path);
    }
    if cx
        .several
        .as_ref()
        .is_some_and(|several| several.matches_rows(path))
    {
        let mut changed = several::shared_rows(ui, cx, item, held, path, &mut |ui, cx, row, at| {
            entry_fields(ui, cx, item, row, at)
        });
        changed |= several::add_row_to_all(ui, cx, item_of, held, path);
        return changed;
    }
    let look = ItemLook::of(cx.root, item);
    let own_look = own.as_ref().map(|own| own.look);
    let in_line = matches!(own_look, Some(OwnLook::InLine { .. }));
    let ordered = !SchemaMark::Unordered.is_on(list_of);
    let noun = schema::called_itself(item).map(str::to_lowercase);
    let noun = noun.unwrap_or_else(|| noun_at(path));
    let id = ui.id().with(("list", path));
    let mut changed = FormChange::default();
    let mut edit = None;
    let count = held.len();
    let mut drawn: Vec<(usize, Rect)> = Vec::new();
    let mut told: Vec<ShownListRow> = Vec::new();
    let probed = cx.is_told(ui);
    let kinds = kinds_once(cx.root, item);
    let taken = kinds.map_or_else(Vec::new, |kinds| taken_once(&kinds, held));
    let in_a_table = look == ItemLook::Cells && own_look.is_none() && count > 0;
    let as_table = in_a_table.then(|| {
        let cells = cells::cells_of(cx.root, item, &[]);
        let room = cells::room_in_table(ui, ordered && count > 1);
        let room = CellRoom::shared(ui, cx, &cells, (room, &held[..]));
        (cells, room)
    });
    let mut entries = |ui: &mut Ui, cx: &mut FormCx, mut table: Option<TableOf>| {
        for (index, entry) in held.iter_mut().enumerate() {
            let entry_path = format!("{path}/{index}");
            let stands_once = taken.iter().any(|word| entry.get(word).is_some());
            let place = RowPlace {
                copies: !stands_once,
                id,
                index,
                count,
                name: format!("{noun} {}", index + 1),
                ordered: ordered && count > 1,
            };
            cx.named = Some((entry_path.clone(), place.name.clone()));
            // What an entry lacks is offered at the entry.
            let around = cx.adds.take();
            let EntryShown {
                rect,
                edit: did,
                open,
                marks,
            } = match (&mut own, &mut table) {
                (
                    Some(OwnEntries {
                        look: OwnLook::InLine { beside },
                        draws,
                        ..
                    }),
                    _,
                ) => {
                    let name = said_of(cx, item, entry, &entry_path);
                    let width = picker::thing_width(ui, &name, true, IN_LINE_GAP) + *beside;
                    picker::wrap_before(ui, width);
                    in_line_entry(
                        ui,
                        cx,
                        &mut **draws,
                        entry,
                        &entry_path,
                        &place,
                        &mut changed,
                    )
                }
                (Some(own), _) => {
                    let draws: DrawsEntry = &mut *own.draws;
                    entry_card(
                        ui,
                        cx,
                        (item, Some(draws)),
                        entry,
                        &entry_path,
                        &place,
                        &mut changed,
                    )
                }
                (None, Some(table)) => {
                    table_row(ui, cx, table, entry, &entry_path, &place, &mut changed)
                }
                (None, None) if look == ItemLook::Card => {
                    let kinds = (item, taken.as_slice());
                    match keyed_line(ui, cx, kinds, entry, &entry_path, &place, &mut changed) {
                        Some(line) => line,
                        None => entry_card(
                            ui,
                            cx,
                            (item, None),
                            entry,
                            &entry_path,
                            &place,
                            &mut changed,
                        ),
                    }
                }
                _ => entry_row(ui, cx, item, entry, &entry_path, &place, &mut changed),
            };
            cx.adds = around;
            cx.drawn(ui, &entry_path, rect);
            drawn.push((index, rect));
            if probed {
                told.push(ShownListRow {
                    said: said_of(cx, item, entry, &entry_path),
                    pointer: entry_path,
                    rect: rect.intersect(ui.clip_rect()),
                    open,
                    marked: list_row::marked(ui, id) == Some(index),
                    marks,
                });
            }
            edit = edit.or(did);
            if table.is_none() && !in_line {
                cx.say_takers(ui, &format!("{path}/{index}"));
            }
        }
    };
    if let Some((cells, room)) = &as_table {
        let (cells, room) = (cells.as_slice(), *room);
        list_row::table(ui, id, |ui, rows| {
            cells::titles(ui, cx, cells, ordered && count > 1);
            let table = TableOf {
                item,
                cells,
                room,
                rows,
            };
            entries(ui, cx, Some(table));
        });
        for index in 0..count {
            cx.say_takers(ui, &format!("{path}/{index}"));
        }
    } else if in_line {
        let line = egui::vec2(ui.available_width(), controls::CONTROL_HEIGHT);
        let side_by_side = Layout::left_to_right(Align::Min).with_main_wrap(true);
        ui.allocate_ui_with_layout(line, side_by_side, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            entries(ui, cx, None);
        });
        for (index, entry) in held.iter_mut().enumerate() {
            let path = format!("{path}/{index}");
            let at_hand = list_row::marked(ui, id) == Some(index);
            let part = EntryPart::Under { at_hand };
            if let Some(own) = &mut own {
                changed |= (own.draws)(ui, cx, entry, EntryAt { path: &path, part });
            }
            error_line(ui, cx, &path);
            cx.say_takers(ui, &path);
        }
    } else {
        entries(ui, cx, None);
    }
    if let Some((from, to)) = controls::dropped_row(ui, id, &drawn) {
        edit = Some(ListEdit::Move(from, to));
    }
    let addable = may_add(cx, item, held, path);
    let (beside, edited) = own.map_or((None, None), |own| (own.beside_adder, own.edited));
    let mut made = None;
    let adder_says = if crate::does::are_lasting(cx.root, item_of) {
        "Add row".to_owned()
    } else {
        schema::title(&noun)
    };
    let adder = ui.horizontal(|ui| {
        let adder = list_row::adder(ui, addable, &adder_says);
        if let Some(beside) = beside {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                changed |= beside(ui, cx);
            });
        }
        adder
    });
    let adder = adder
        .inner
        .on_disabled_hover_text(format!("Every {noun} there is is listed"));
    if probed {
        let heading = path.rsplit('/').find(|part| part.parse::<usize>().is_err());
        shown::list(
            ui.ctx(),
            ShownList {
                pointer: path.to_owned(),
                heading: schema::title(several::without_shape(heading.unwrap_or_default())),
                rows: told,
                add: Some(adder.rect).filter(|rect| ui.clip_rect().intersects(*rect)),
            },
        );
    }
    super::adds::add_refused(ui, cx, &adder, path);
    // Where the one asked for lands, while it is asked for.
    let landing = id.with("lands");
    let asks = asked_first(cx, item_of, path).is_some() || kinds_once(cx.root, item_of).is_some();
    let below = match edit {
        Some(ListEdit::Below(index)) if asks => {
            edit = None;
            addable.then_some(index + 1)
        }
        _ => None,
    };
    let wanted = adder.clicked() || below.is_some();
    if wanted {
        ui.data_mut(|data| data.insert_temp(landing, below.unwrap_or(held.len())));
    }
    let fresh = fresh_once_asked(ui, cx, &adder, (item_of, held), path, wanted);
    if let Some(fresh) = fresh {
        let lands: Option<usize> = ui.data(|data| data.get_temp(landing));
        let lands = lands.unwrap_or(held.len()).min(held.len());
        let added = format!("{path}/{lands}");
        open_to_fill(cx, item_of, &fresh, &added);
        made = lands.checked_sub(1).map(ListEdit::Below);
        held.insert(lands, fresh);
        list_row::mark(ui, id, Some(lands));
        cx.come_to(&added);
        cx.row_added(added);
        cx.state.adding_at(path, path);
        changed = FormChange::at(path);
    }
    if let Some(edit) = edit {
        made = Some(edit);
        let adds = matches!(edit, ListEdit::Copy(_) | ListEdit::Below(_));
        let before = match edit {
            ListEdit::Move(..) => true,
            ListEdit::Copy(index) | ListEdit::Below(index) | ListEdit::Remove(index) => {
                index + 1 < held.len()
            }
        };
        let told = cx.terms.reordered.get(path.trim_start_matches('/'));
        if let Some(told) = told.filter(|_| before) {
            cx.state.status.push((*told).to_owned());
        }
        let at_hand = edit.make(held, |held| {
            addable.then(|| fresh_item(cx, item_of, held, path))
        });
        match at_hand.filter(|_| adds) {
            Some(index) => {
                let added = format!("{path}/{index}");
                open_to_fill(cx, item_of, &held[index], &added);
                cx.come_to(&added);
                cx.row_added(added);
            }
            None => cx.rows_changed(),
        }
        match at_hand {
            Some(index) => list_row::focus(ui, id, index),
            None => list_row::mark(ui, id, None),
        }
        cx.state.adding_at(path, path);
        changed = FormChange::at(path);
    }
    if let Some(edited) = edited {
        *edited = made;
    }
    changed
}

/// What one thing of `table` is called where the list it is added to says the rest: a *type* among
/// the types of a skill.
fn short_name(table: &str) -> String {
    let one = lists::one_of_kind(table);
    words::capitalised(one.rsplit(' ').next().unwrap_or(&one))
}

/// The things of a table a field names, side by side, each with a mark that takes it off, and what
/// adds one more. One alone is written without a list where the field takes that too.
pub(super) fn names_of_things(
    ui: &mut Ui,
    cx: &mut FormCx,
    (field, table): (&Value, &str),
    value: &mut Value,
    path: &str,
) -> FormChange {
    let listed = matches!(
        schema::kind(cx.root, schema::non_null(cx.root, field)),
        SchemaKind::Array(_)
    );
    let mut held: Vec<String> = match &*value {
        Value::String(one) => vec![one.clone()],
        Value::Array(several) => {
            let names = several.iter().filter_map(Value::as_str);
            names.map(str::to_owned).collect()
        }
        _ => Vec::new(),
    };
    let one = short_name(table);
    let empty = cx.said_while_empty();
    let mut changed = false;
    let mut told = Vec::new();
    let mut adder = None;
    let around = std::mem::take(&mut cx.autofocus);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        let mut off = None;
        for (index, key) in held.iter().enumerate() {
            let at = format!("{path}/{index}");
            let shown = picker::named(ui, cx, table, key);
            cx.leads(&shown.opens, || FormAction::OpenRow {
                table: table.to_owned(),
                key: key.clone(),
            });
            if shown.off.clicked() {
                off = Some(index);
            }
            cx.drawn(ui, &at, shown.rect);
            told.push(ShownListRow {
                pointer: at,
                said: name_in(cx.project, table, key),
                rect: shown.rect.intersect(ui.clip_rect()),
                open: None,
                marked: false,
                marks: RowMarks {
                    remove: Some(shown.off.rect),
                    ..RowMarks::default()
                },
            });
        }
        if let Some(index) = off {
            held.remove(index);
            changed = true;
        }
        if held.is_empty()
            && !changed
            && let Some(empty) = empty.filter(|empty| !empty.is_empty())
        {
            ui.label(face::small_faint(empty));
        }
        cx.autofocus = around;
        let at = match held.len() {
            0 if !listed => path.to_owned(),
            next => format!("{path}/{next}"),
        };
        let (rect, picked) = picker::row_added_by_name(ui, cx, table, (path, &at), &one);
        adder = Some(rect);
        if let Some(picked) = picked
            && !held.contains(&picked)
        {
            held.push(picked);
            cx.state.adding_at(path, path);
            changed = true;
        }
    });
    if cx.is_told(ui) {
        let heading = path.rsplit('/').next().unwrap_or_default();
        shown::list(
            ui.ctx(),
            ShownList {
                pointer: path.to_owned(),
                heading: schema::label(heading, field),
                rows: told,
                add: adder.filter(|rect| ui.clip_rect().intersects(*rect)),
            },
        );
    }
    if !changed {
        return FormChange::default();
    }
    *value = match held.as_slice() {
        [] if !listed => Value::Null,
        [one] if !listed => Value::from(one.as_str()),
        several => Value::from(several),
    };
    FormChange::at(path)
}

/// An entry of a list as it was drawn, and what was done to it.
struct EntryShown {
    rect: Rect,
    edit: Option<ListEdit>,
    /// Whether its card is open, for one drawn on a card.
    open: Option<bool>,
    marks: RowMarks,
}

/// What the entry of a list at `path` holds, in a sentence.
fn said_of(cx: &FormCx, item: &Value, entry: &Value, path: &str) -> String {
    if let Some(line) = cx.lines.get(path) {
        return line.clone();
    }
    let kind = TypeTag::of_json(entry).map(|tag| schema::title(&tag));
    let said = super::worded(cx, item, entry).unwrap_or_else(|| sentence(cx, item, entry));
    let said = Some(said).filter(|said| !said.is_empty());
    kind.into_iter().chain(said).collect::<Vec<_>>().join(" · ")
}

struct RowPlace {
    id: Id,
    index: usize,
    count: usize,
    name: String,
    ordered: bool,
    /// Whether the list may hold another of its kind.
    copies: bool,
}

impl RowPlace {
    fn row(&self) -> ListRow<'_> {
        ListRow {
            list: self.id,
            index: self.index,
            name: &self.name,
            ordered: self.ordered,
            copies: self.copies,
            kept: None,
        }
    }

    /// Whether the keys are about the row though nothing has the keyboard, which a row that
    /// `takes` it gets as a box of it is left.
    fn answers(&self, ui: &Ui, cx: &FormCx, takes: bool) -> bool {
        let head = takes.then(|| self.id.with(self.index));
        cx.row_answers(ui, self.id, self.index, head)
    }
}

/// How an entry of a list is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemLook {
    /// One control across its row.
    One,
    /// A few plain fields side by side, under headings.
    Cells,
    /// A card that folds to a sentence.
    Card,
}

const MOST_CELLS: usize = 4;
/// The least of a row left beside what it holds.
const PRESSED: f32 = 40.0;

impl ItemLook {
    fn of(root: &Value, item: &Value) -> ItemLook {
        match Holding::of(root, item) {
            Holding::Row | Holding::List | Holding::Map | Holding::Given => ItemLook::One,
            Holding::Choice => ItemLook::Card,
            Holding::Part => {
                let mut fields = schema::properties(item);
                fields.retain(|(_, field)| !SchemaMark::Wire.is_on(field));
                let plain = fields.iter().all(|(_, field)| cells::is_plain(root, field));
                let few = (1..=MOST_CELLS).contains(&fields.len());
                let tabled = SchemaMark::Tabled.is_on(item);
                if tabled || few && plain && schema::flattened_variants(root, item).is_empty() {
                    ItemLook::Cells
                } else {
                    ItemLook::Card
                }
            }
        }
    }
}

/// Words picked out of those there are: each on or off.
fn listed_words(
    ui: &mut Ui,
    cx: &FormCx,
    item: &Value,
    held: &mut Vec<Value>,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    ui.horizontal_wrapped(|ui| {
        for word in schema::words_of(cx.root, item) {
            let on = held.iter().any(|held| held.as_str() == Some(&word));
            if !on && !crate::does::fits_now(cx, path, &word) {
                continue;
            }
            let called = schema::called(cx.root, item, &word);
            if chip::toggle(ui, &called, on).clicked() {
                if on {
                    held.retain(|held| held.as_str() != Some(&word));
                } else {
                    held.push(Value::String(word));
                }
                changed = FormChange::at(path);
            }
        }
    });
    changed
}

/// The rows of a table as they are drawn.
struct TableOf<'a, 't> {
    item: &'a Value,
    cells: &'a [Cell<'a>],
    room: CellRoom,
    rows: &'t mut RowTable,
}

fn table_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    table: &mut TableOf,
    entry: &mut Value,
    entry_path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let TableOf {
        item, cells, room, ..
    } = *table;
    let shown = place.row().show_in(ui, table.rows, |ui, part| match part {
        TablePart::Cells => {
            *changed |= cells::show(ui, cx, (item, cells, room), entry, entry_path);
        }
        TablePart::Under => {
            cells::wrong(ui, cx, cells, entry, entry_path);
            error_line(ui, cx, entry_path);
        }
    });
    row_shown(ui, cx, shown, place)
}

/// The row `shown` at `place`, with what its marks or the keys did to it.
fn row_shown(ui: &Ui, cx: &FormCx, shown: RowShown, place: &RowPlace) -> EntryShown {
    let keys = shown.keys || place.answers(ui, cx, true);
    let edit = match shown.act {
        Some(RowAct::Copy) => Some(ListEdit::Copy(place.index)),
        Some(RowAct::Remove) => Some(ListEdit::Remove(place.index)),
        None if keys => row_keys(ui, place.id, place.index, place.count),
        None => None,
    };
    EntryShown {
        rect: shown.rect,
        edit: allowed(edit, place),
        open: None,
        marks: shown.marks,
    }
}

/// A row of one control.
fn entry_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    entry: &mut Value,
    entry_path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let shown = place.row().show(ui, |ui| {
        // What is left of the row is where it is pressed to have the keys.
        let room = ui.available_width() - PRESSED;
        let width = values::width_of(cx.root, item).map_or(room, |width| width.min(room));
        ui.allocate_ui_with_layout(
            egui::vec2(width, controls::CONTROL_HEIGHT),
            egui::Layout::top_down(egui::Align::Min),
            |ui| *changed |= value(ui, cx, item, entry, entry_path),
        );
        error_line(ui, cx, entry_path);
    });
    row_shown(ui, cx, shown, place)
}

/// A row that says what it is by its one key and holds a few plain values, on one line: its kind,
/// then its values. None for a row that holds more, which folds on a card.
///
/// It is picked among the kinds that may stand in the list, those `taken` by another row left out.
fn keyed_line(
    ui: &mut Ui,
    cx: &mut FormCx,
    (item, taken): (&Value, &[&str]),
    entry: &mut Value,
    entry_path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> Option<EntryShown> {
    let root = cx.root;
    let (word, body) = schema::keyed_row(root, item, entry)?;
    let body = schema::non_null(root, body);
    let fields = schema::properties(body);
    let plain = fields.iter().all(|(_, field)| cells::is_plain(root, field));
    if !(1..=MOST_CELLS).contains(&fields.len()) || !plain {
        return None;
    }
    let kinds: Vec<(&String, &Value)> = schema::alternatives(schema::non_null(root, item))
        .iter()
        .filter_map(|kind| schema::only_field(schema::resolve(root, kind)))
        .filter(|(kind, _)| *kind == word || !taken.contains(&kind.as_str()))
        .collect();
    let titles: Vec<String> = kinds.iter().map(|(kind, _)| schema::title(kind)).collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let picked = kinds.iter().position(|(kind, _)| *kind == word);
    let held_at = format!("{entry_path}/{}", locate::escape(word));
    let shown = place.row().show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let width = field::kinds_width(ui, titles.iter().map(String::as_str));
            let kind = ui.scope(|ui| values::one_of(ui, cx, &choices, picked, entry_path, width));
            let told = ("Kind", &Standing::Set { off: false }, entry_path);
            let kind_shown = field::FieldShown {
                rect: kind.response.rect,
                boxed: kind.response.rect,
                beside: field::Beside::default(),
            };
            let said = picked.map(|picked| titles[picked].clone());
            super::report(ui, cx, told, said, &kind_shown);
            if let Some(index) = kind.inner {
                let (kind, held) = kinds[index];
                *entry = keyed_fresh(cx, kind, held);
                *changed |= FormChange::at(entry_path);
            } else if let Some(held) = entry.get_mut(word.as_str()) {
                let unasked = class::unasked(cx, word, held);
                let cells = cells::cells_of(root, body, unasked);
                let room = {
                    let room = ui.available_width() - PRESSED;
                    let room = cells::room_beside_labels(ui, &cells, room);
                    CellRoom::shared(ui, cx, &cells, (room, std::slice::from_ref(held)))
                };
                let edited = cells::labelled(ui, cx, (body, &cells, room), held, &held_at);
                if edited.is_some() {
                    class::settle(cx, word, held);
                }
                *changed |= edited;
            }
        });
        if let Some(held) = entry.get(word.as_str()) {
            let cells = cells::cells_of(root, body, class::unasked(cx, word, held));
            cells::wrong(ui, cx, &cells, held, &held_at);
        }
        error_line(ui, cx, entry_path);
    });
    Some(row_shown(ui, cx, shown, place))
}

/// `edit`, unless the order means nothing or the list holds no other of its kind.
fn allowed(edit: Option<ListEdit>, place: &RowPlace) -> Option<ListEdit> {
    edit.filter(|edit| match edit {
        ListEdit::Move(..) => place.ordered,
        ListEdit::Copy(_) => place.copies,
        ListEdit::Remove(_) | ListEdit::Below(_) => true,
    })
}

fn entry_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    (item, own): (&Value, Option<DrawsEntry>),
    entry: &mut Value,
    path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let folds = cx.folds_at(path);
    let open = cx.state.unfolded.contains(&folds);
    let revision = cx.project.files.revision();
    let mut edit = None;
    let mut asked = None;
    let mut stand = RowMarks::default();
    let mut adder = super::adds::EntryAdder::new(place.id.with(place.index));
    let card = |ui: &mut Ui| {
        let variants = schema::tagged_variants(cx.root, item);
        let kind = schema::variant_of(&variants, entry);
        let owner = crate::does::lasts_with(cx, path);
        let lasts = crate::does::lasting_said(cx.project, cx.root, item, entry, owner);
        let line = cx.lines.get(path).cloned();
        let sentence = line.unwrap_or_else(|| match lasts {
            Some(_) => String::new(),
            None => sentence(cx, item, entry),
        });
        let title = lasts.map(|said| words::clip(&said, SENTENCE));
        let title = title.unwrap_or_else(|| match kind {
            Some(variant) => schema::title(&variant.tag),
            None => of_thing(cx, item, entry).unwrap_or_else(|| schema::title(&place.name)),
        });
        let sentence = match sentence.strip_prefix(&title) {
            Some(rest) => rest.trim_start_matches(" · ").to_owned(),
            None => sentence,
        };
        let note = npc::note_of(cx, path);
        FoldCard {
            id: place.id.with(place.index),
            title: &title,
            sentence: &sentence,
            state: FieldState::Set { off: false },
            said: None,
            open,
            marked: cx.is_page && list_row::is_held(ui, place.id, place.index),
            room: cx.room,
        }
        .show_with(
            ui,
            &mut adder,
            |adder, ui| {
                if let Some(note) = note {
                    ui.label(face::small_faint(note));
                }
                edit = marks(ui, place, &mut stand);
                if open {
                    adder.keep(ui);
                }
            },
            |adder, ui| {
                error_line(ui, cx, path);
                cx.within += 1;
                let (edited, lacks) = cx.lacking(|cx| match own {
                    Some(draws) => {
                        let part = EntryPart::Whole;
                        draws(ui, cx, entry, EntryAt { path, part })
                    }
                    None => entry_fields(ui, cx, item, entry, path),
                });
                cx.within -= 1;
                *changed |= edited;
                *changed |= adder.show(ui, cx, &lacks, (entry, path));
                asked = npc::picks_basic_attack(ui, cx, path);
            },
        )
    };
    // The fields of an open card are told of and come to while they are out of view too.
    let (rect, turned) = if open {
        let shown = card(ui);
        (shown.rect, shown.turned)
    } else {
        let id = place.id.with(place.index).with("folded");
        let shown = panel::in_view(ui, (id, revision), card);
        let turned = shown.inner.is_some_and(|shown| shown.turned);
        (shown.response.rect, turned)
    };
    edit = edit.or(asked);
    if turned {
        cx.state.turn(&folds, open);
    }
    if open {
        list_row::hold_within(ui, place.id, place.index, rect);
    }
    let answers = place.answers(ui, cx, false);
    let head = place.id.with(place.index).with("head");
    if answers {
        edit = edit.or_else(|| card_keys(ui, place));
    } else if ui.memory(|memory| memory.has_focus(head)) {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..egui::EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(head, filter));
        edit = edit.or_else(|| card_keys(ui, place));
    }
    EntryShown {
        rect,
        edit: allowed(edit, place),
        open: Some(open),
        marks: stand,
    }
}

/// What the thing is called that `entry` is of, where the first of its fields names one.
fn of_thing(cx: &FormCx, item: &Value, entry: &Value) -> Option<String> {
    let shape = schema::settle(cx.root, item, entry);
    let (name, field) = schema::properties(shape).into_iter().next()?;
    schema::table_of(schema::non_null(cx.root, field))?;
    Some(name_of_thing(cx.project, entry.get(name)?.as_str()?))
}

/// The fields of an entry of a list of larger things: which of several it is first, where it is one.
fn entry_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    entry: &mut Value,
    path: &str,
) -> FormChange {
    let around = std::mem::replace(&mut cx.boosts, BoostAmount::of_row(entry, path));
    let changed = shaped_entry(ui, cx, item, entry, path);
    let boost = std::mem::replace(&mut cx.boosts, around);
    if let Some(boost) = boost.filter(|_| changed.is_some())
        && let Some(body) = entry.get_mut(BOOSTS)
    {
        boost.settle(cx, body);
    }
    changed
}

fn shaped_entry(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    entry: &mut Value,
    path: &str,
) -> FormChange {
    if let Some(changed) = choices::keyed(ui, cx, item, entry, path) {
        return changed;
    }
    let SchemaKind::Union(variants) = schema::kind(cx.root, item) else {
        return value(ui, cx, item, entry, path);
    };
    let mut changed = choices::variant(ui, cx, &variants, entry, path);
    ui.add_space(2.0);
    changed |= choices::variant_body(ui, cx, &variants, entry, path);
    changed
}

fn marks(ui: &mut Ui, place: &RowPlace, stand: &mut RowMarks) -> Option<ListEdit> {
    let mut edit = None;
    if place.ordered {
        stand.grip = Some(controls::drag_handle(ui, place.id, place.index).rect);
    }
    let said = format!("Copy {}", place.name);
    if place.copies {
        let copy = glyph::button(ui, glyph::Mark::Duplicate, 16.0, theme::FAINT, &said);
        stand.copy = Some(copy.rect);
        if copy.clicked() {
            edit = Some(ListEdit::Copy(place.index));
        }
    }
    edit.or(removal(ui, place, stand))
}

fn removal(ui: &mut Ui, place: &RowPlace, stand: &mut RowMarks) -> Option<ListEdit> {
    let remove = controls::remove(ui, &format!("Remove {}", place.name));
    stand.remove = Some(remove.rect);
    (remove.clicked()).then_some(ListEdit::Remove(place.index))
}

/// An entry a view draws in a line with the others: at hand once it is pressed, with a cross at its
/// end unless it is the only one.
fn in_line_entry(
    ui: &mut Ui,
    cx: &mut FormCx,
    draws: DrawsEntry,
    entry: &mut Value,
    path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let mut stand = RowMarks::default();
    let mut edit = None;
    let shown = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = BEFORE_CROSS;
        let removable = place.count > 1;
        let room = ui.available_width() - if removable { REMOVES } else { 0.0 };
        let around = std::mem::replace(&mut cx.in_a_cell, true);
        ui.scope(|ui| {
            ui.set_max_width(room.max(0.0));
            let part = EntryPart::InLine;
            *changed |= draws(ui, cx, entry, EntryAt { path, part });
        });
        cx.in_a_cell = around;
        if removable {
            edit = removal(ui, place, &mut stand);
        }
    });
    let rect = shown.response.rect;
    let pressed = ui.input(|input| input.pointer.primary_pressed());
    if pressed && ui.rect_contains_pointer(rect) {
        list_row::mark(ui, place.id, Some(place.index));
    }
    EntryShown {
        rect,
        edit,
        open: None,
        marks: stand,
    }
}

/// The gap between the parts of an entry a view draws in a line.
pub(crate) const IN_LINE_GAP: f32 = 4.0;
/// The gap before the cross at the end of an entry a view draws in a line.
const BEFORE_CROSS: f32 = 2.0;
/// The room of that cross and the gap before it.
pub(crate) const REMOVES: f32 = 16.0 + BEFORE_CROSS;

/// What the keys do to a card, whose title has them: confirming folds it, as pressing it does.
fn card_keys(ui: &Ui, place: &RowPlace) -> Option<ListEdit> {
    let moved = ui.input_mut(|input| EditorKey::Reorder.take_arrow(input));
    if let Some([_, down]) = moved {
        let to = place.index.checked_add_signed(down as isize)?;
        return (to < place.count).then_some(ListEdit::Move(place.index, to));
    }
    if ui.input_mut(|input| EditorKey::Duplicate.consume(input)) {
        return Some(ListEdit::Copy(place.index));
    }
    let gone = ui.input_mut(|input| EditorKey::Delete.consume(input));
    gone.then_some(ListEdit::Remove(place.index))
}

/// What `value`, which `schema` describes, holds, in a sentence.
pub(super) fn sentence(cx: &FormCx, schema: &Value, value: &Value) -> String {
    sentence_in(cx.project, cx.root, schema, value)
}

/// What `value`, which `schema` of `root` describes, holds, as `sentence` says it.
pub(crate) fn sentence_in(
    project: &Project,
    root: &Value,
    schema: &Value,
    value: &Value,
) -> String {
    match value {
        Value::Array(items) => {
            if let Some(shape) = schema::stacks_of(root, schema).filter(|_| !items.is_empty()) {
                return words::clip(&super::said_stacks(project, &shape, value), SENTENCE);
            }
            let of = schema::kind(root, schema);
            let named: Option<Vec<String>> = match of {
                SchemaKind::Array(item) => items
                    .iter()
                    .map(|entry| worded_in(project, root, item, entry))
                    .collect(),
                _ => None,
            };
            match named {
                Some(named) if !named.is_empty() => words::clip(&named.join(" · "), SENTENCE),
                _ => match items.len() {
                    0 => "none".to_owned(),
                    count => format!("{count} in it"),
                },
            }
        }
        Value::Object(_) if crate::does::is_script(root, schema) => {
            words::counted(written_nodes(value).count(), "node")
        }
        Value::Object(fields) => {
            if let Some(said) = crate::does::lasting_said(project, root, schema, value, None) {
                return words::clip(&said, SENTENCE);
            }
            if let Some((word, held)) = schema::keyed_row(root, schema, value) {
                let said = fields
                    .get(word)
                    .map(|body| sentence_in(project, root, held, body));
                let said = format!("{} {}", schema::title(word), said.unwrap_or_default());
                return words::clip(said.trim_end(), SENTENCE);
            }
            let shape = schema::settle(root, schema, value);
            let reader = project.reader();
            let said = schema::summary_of(root, shape, value);
            let mut parts = Vec::new();
            for part in said.split(" · ").filter(|part| !part.is_empty()) {
                let table = engine::core::content::table_of(part);
                let file = table.is_some_and(|table| reader.scope().files_named(table).is_some());
                parts.push(if file {
                    name_of_thing(project, part)
                } else if AssetKind::of(part).is_some() {
                    title_of_file(part)
                } else {
                    part.to_owned()
                });
            }
            words::clip(&parts.join(" · "), SENTENCE)
        }
        Value::Null => String::new(),
        _ => worded_in(project, root, schema, value).unwrap_or_default(),
    }
}

const SENTENCE: usize = 90;

/// What one entry of the list at `path` is called: *skill* of *skills*.
pub(super) fn noun_at(path: &str) -> String {
    let named = path
        .rsplit('/')
        .find(|part| !part.is_empty() && part.parse::<usize>().is_err());
    named.map_or_else(
        || "entry".to_owned(),
        |name| words::singular(&schema::title(several::without_shape(name)).to_lowercase()),
    )
}

/// Whether a list may take another entry: one of anything but names or files always, one of files
/// while the game holds any file of their kind, one of names while a name is left unlisted.
fn may_add(cx: &FormCx, item: &Value, held: &[Value], path: &str) -> bool {
    if let Some(table) = schema::table_of(item) {
        return cx.nearby().holds_content(table);
    }
    unlisted(cx, item, held, path).is_none_or(|item| item.is_some())
}

/// What a new entry of a list of names or files is so that it is valid as it lands: the first name
/// the body lists that the list doesn't hold yet, or none when it holds them all; or the
/// nearest file it doesn't hold yet, else the nearest. None for a list of anything else, and for
/// one of names made up in it once it holds all there are.
fn unlisted(cx: &FormCx, item: &Value, held: &[Value], path: &str) -> Option<Option<String>> {
    let listed: Vec<&str> = held.iter().filter_map(Value::as_str).collect();
    if let Some(table) = schema::table_of(item) {
        let nearby = cx.nearby();
        return Some(
            nearby
                .content_besides(table, &listed)
                .or_else(|| nearby.content(table)),
        );
    }
    let marker = schema::marker(item)?;
    if let Some(words) = values::settings_words(cx.project, marker) {
        let mut words = words.into_iter().map(|(word, _)| word);
        return Some(words.find(|word| !listed.contains(&word.as_str())));
    }
    let kind = NameKind::of_mark(marker)?;
    let at = format!("{path}/{}", held.len());
    let row = cx.row_table.as_deref().zip(cx.row_key.as_deref());
    let known = (cx.content.as_ref())
        .and_then(|content| body_names::known(content, kind, row, &at))
        .unwrap_or_default();
    let next = (known.into_iter())
        .map(|choice| choice.name)
        .find(|name| !listed.contains(&name.as_str()));
    (next.is_some() || !body_names::made_up(kind, row, &at)).then_some(next)
}

fn names(cx: &FormCx, kind: NameKind, path: &str) -> Option<Vec<NameChoice>> {
    let row = cx.row_table.as_deref().zip(cx.row_key.as_deref());
    body_names::choices(cx.content.as_ref()?, kind, row, path)
}

/// Which thing a new entry of a list is of, asked before the entry lands.
pub(super) struct AskedFirst {
    /// The fields that lead to the name of the thing in the entry: none where the entry is the
    /// name itself.
    within: Vec<String>,
    of: AskedOf,
    /// What it may be of instead of a thing.
    or: Option<AskedWords>,
}

/// What a new entry of a list may be of.
enum AskedOf {
    /// A thing of one of these tables.
    Things(Vec<String>),
    /// A media file.
    Media(AssetKind),
}

/// The words an entry may hold in the place of the name of a thing.
struct AskedWords {
    field: String,
    title: String,
    /// Each with what it is called.
    words: Vec<(String, String)>,
}

impl AskedFirst {
    pub fn naming(field: &str, table: &str) -> AskedFirst {
        AskedFirst {
            within: vec![field.to_owned()],
            of: AskedOf::Things(vec![table.to_owned()]),
            or: None,
        }
    }

    /// Asks at `opener` which it is, for the entry being added at `path`, once `wanted`.
    pub fn ask(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        opener: &egui::Response,
        path: &str,
        wanted: bool,
    ) -> Option<PickedKey> {
        let tables: Vec<&str> = match &self.of {
            AskedOf::Things(tables) => tables.iter().map(String::as_str).collect(),
            AskedOf::Media(kind) => {
                let source = AssetSource::of(*kind, path);
                return picker::asked_of(ui, cx, opener, &source, path, wanted);
            }
        };
        let source = RowSource::tables(&tables, path).asking();
        let source = match &self.or {
            Some(or) => source.or_words_under(or.title.clone(), or.words.clone()),
            None => source,
        };
        picker::asked_of(ui, cx, opener, &source, path, wanted)
    }

    /// The entry's own field that names it, where that names one kind of thing and so can wait for it.
    pub fn own_field(&self) -> Option<&str> {
        let one_kind = match &self.of {
            AskedOf::Things(tables) => tables.len() == 1,
            AskedOf::Media(_) => true,
        };
        match self.within.as_slice() {
            [field] if one_kind => Some(field),
            _ => None,
        }
    }

    /// The entry `fresh` as one of what was `picked`.
    pub fn answered(&self, mut fresh: Value, picked: &PickedKey) -> Value {
        let word = (self.or.iter())
            .find(|or| or.words.iter().any(|(word, _)| *word == picked.key))
            .map(|or| std::slice::from_ref(&or.field));
        let mut named = &mut fresh;
        for field in word.unwrap_or(&self.within) {
            if !named.is_object() {
                *named = Value::Object(Map::new());
            }
            named = &mut named[field.as_str()];
        }
        *named = Value::String(picked.key.clone());
        fresh
    }
}

/// What a new entry of a list of `item_of` is asked for before it lands: which thing it is, where
/// it is one, as it can't wait for it, nor is the nearest any better a guess than another. A row
/// that names a thing among its fields lands and waits for it there, but where no row can: on the
/// page of what every thing of a kind starts from, and in what stands in a scene. One that names it
/// only within a part it can't be without has no place of its own to wait in, and one that names a
/// thing of either of two kinds can't say which it waits for, so they ask, as does one that may
/// hold a word in the place of a thing. Nothing where an entry names no thing.
pub(super) fn asked_first(cx: &FormCx, item_of: &Value, path: &str) -> Option<AskedFirst> {
    let item = schema::resolve(cx.root, item_of);
    let list = several::without_shape(path.trim_start_matches('/'));
    if let Some((thing, word)) = cx.terms.either.get(list) {
        return Some(either_of(cx.root, item, thing, word));
    }
    if let Some(of) = named_by(item) {
        return Some(AskedFirst {
            within: Vec::new(),
            of,
            or: None,
        });
    }
    let asked = named_within(cx.root, item)?;
    let waits = cx.is_page && cx.starts.is_none() && asked.own_field().is_some();
    (!waits).then_some(asked)
}

/// What an entry of `item` is asked for that names a thing in its field `thing` or holds a word in
/// its field `word`.
fn either_of(root: &Value, item: &Value, thing: &str, word: &str) -> AskedFirst {
    let things = schema::non_null(root, schema::property(item, thing));
    let says = schema::property(item, word);
    let holds = schema::non_null(root, says);
    let words = schema::words_of(root, holds).into_iter().map(|word| {
        let called = schema::called(root, holds, &word);
        (word, called)
    });
    AskedFirst {
        within: vec![thing.to_owned()],
        of: AskedOf::Things(tables_of(root, things)),
        or: Some(AskedWords {
            field: word.to_owned(),
            title: schema::label(word, says),
            words: words.collect(),
        }),
    }
}

/// Opens `entry`, an entry of `item_of` just added at `row`, where what it is made of is still to
/// be said.
fn open_to_fill(cx: &mut FormCx, item_of: &Value, entry: &Value, row: &str) {
    if let Some(waits) = waiting_box(cx.root, item_of, entry, row) {
        cx.open_waiting(row, waits);
    } else if crate::does::are_lasting(cx.root, item_of) {
        cx.open_added(row);
    }
}

/// The box of `entry`, an entry of `item_of` just added at `row`, that waits for the thing the
/// entry names among its fields: none where it names it already, or names none there.
pub(super) fn waiting_box(
    root: &Value,
    item_of: &Value,
    entry: &Value,
    row: &str,
) -> Option<String> {
    let item = schema::resolve(root, item_of);
    if named_by(item).is_some() {
        return None;
    }
    if let Some((word, holds)) = schema::keyed_row(root, item, entry) {
        let held = entry.get(word.as_str())?;
        return waiting_box(
            root,
            holds,
            held,
            &format!("{row}/{}", locate::escape(word)),
        );
    }
    let asked = named_within(root, item)?;
    let field = asked.own_field()?;
    let waits = entry.get(field).is_none();
    waits.then(|| format!("{row}/{}", locate::escape(field)))
}

/// The first thing `object` can't be without naming: among its own fields, or else among those of
/// its parts.
fn named_within(root: &Value, object: &Value) -> Option<AskedFirst> {
    let needed = schema::required(object);
    let fields: Vec<(&String, &Value)> = schema::properties(object)
        .into_iter()
        .filter(|(name, _)| needed.contains(&name.as_str()))
        .map(|(name, field)| (name, schema::resolve(root, schema::non_null(root, field))))
        .collect();
    let own = fields.iter().find_map(|(name, field)| {
        Some(AskedFirst {
            within: vec![(*name).clone()],
            of: named_of(root, field)?,
            or: None,
        })
    });
    own.or_else(|| {
        let parts = fields.iter().filter(|(_, field)| {
            named_of(root, field).is_none()
                && matches!(schema::kind(root, field), SchemaKind::Object)
        });
        parts.into_iter().find_map(|(name, field)| {
            let mut asked = named_within(root, field)?;
            asked.within.insert(0, (*name).clone());
            Some(asked)
        })
    })
}

/// What `field` names one of, where it can be nothing else.
fn named_of(root: &Value, field: &Value) -> Option<AskedOf> {
    named_by(field).or_else(|| {
        let tables = tables_of(root, field);
        (!tables.is_empty()).then_some(AskedOf::Things(tables))
    })
}

/// What a text of `field` names one of by itself.
fn named_by(field: &Value) -> Option<AskedOf> {
    if let Some(table) = schema::table_of(field) {
        return Some(AskedOf::Things(vec![table.to_owned()]));
    }
    let media = SchemaMark::Asset.text_on(field)?;
    media.parse().ok().map(AskedOf::Media)
}

/// The kinds of thing `field` names one of: none where it may be anything else.
fn tables_of(root: &Value, field: &Value) -> Vec<String> {
    let table = |field: &Value| schema::table_of(field).map(str::to_owned);
    if let Some(one) = table(field) {
        return vec![one];
    }
    let kinds = schema::alternatives(field).iter();
    let kinds = kinds.map(|kind| table(schema::resolve(root, kind)));
    kinds.collect::<Option<_>>().unwrap_or_default()
}

/// A new entry of the list at `path`, `held` its entries now, once it is `wanted`: at once, or,
/// where it is asked which thing it is of, once one is picked in the list that opens at `adder`.
pub(super) fn fresh_once_asked(
    ui: &mut Ui,
    cx: &mut FormCx,
    adder: &egui::Response,
    (item_of, held): (&Value, &[Value]),
    path: &str,
    wanted: bool,
) -> Option<Value> {
    if let Some(kinds) = kinds_once(cx.root, item_of) {
        return kind_asked(ui, cx, adder, (&kinds, held), wanted);
    }
    let Some(asked) = asked_first(cx, item_of, path) else {
        return wanted.then(|| fresh_item(cx, item_of, held, path));
    };
    let added = format!("{path}/{}", held.len());
    let picked = asked.ask(ui, cx, adder, &added, wanted)?;
    Some(asked.answered(fresh_item(cx, item_of, held, path), &picked))
}

/// A kind of row of a list whose rows each say by their one key which they are.
struct RowKind<'a> {
    word: &'a str,
    /// The shape of what a row holds under the word.
    holds: &'a Value,
    /// Whether a list holds one of them at most.
    once: bool,
}

/// The kinds of the rows of a list of `item`, where one of them may stand in it once only.
fn kinds_once<'a>(root: &'a Value, item: &'a Value) -> Option<Vec<RowKind<'a>>> {
    let kinds = schema::alternatives(schema::non_null(root, item)).iter();
    let kinds = kinds.map(|kind| {
        let kind = schema::resolve(root, kind);
        let (word, holds) = schema::only_field(kind)?;
        Some(RowKind {
            word,
            holds,
            once: SchemaMark::Once.is_on(kind),
        })
    });
    let kinds: Vec<RowKind> = kinds.collect::<Option<_>>()?;
    kinds.iter().any(|kind| kind.once).then_some(kinds)
}

/// The words of those of `kinds` that `held` has a row of and can take no other.
fn taken_once<'a>(kinds: &[RowKind<'a>], held: &[Value]) -> Vec<&'a str> {
    let stands = |kind: &&RowKind| held.iter().any(|row| row.get(kind.word).is_some());
    let taken = kinds.iter().filter(|kind| kind.once).filter(stands);
    taken.map(|kind| kind.word).collect()
}

/// A new row of the one of `kinds` picked in the menu under `adder`, which opens once `wanted`.
fn kind_asked(
    ui: &Ui,
    cx: &FormCx,
    adder: &egui::Response,
    (kinds, held): (&[RowKind], &[Value]),
    wanted: bool,
) -> Option<Value> {
    let taken = taken_once(kinds, held);
    let menu = egui::Popup::menu(adder);
    if wanted && !adder.clicked() {
        egui::Popup::open_id(ui.ctx(), menu.get_id());
    }
    let picked = menu.show(|ui| {
        let mut picked = None;
        for kind in kinds {
            let stands = taken.contains(&kind.word);
            let entry = ui::menu::entry_if(ui, !stands, schema::title(kind.word));
            let entry = ui::menu::refused(entry, stands.then_some("already there"));
            if entry.clicked() {
                picked = Some(kind);
            }
        }
        picked
    });
    let kind = picked?.inner?;
    Some(keyed_fresh(cx, kind.word, kind.holds))
}

/// A new row of the kind `word`, which holds what `holds` describes.
fn keyed_fresh(cx: &FormCx, word: &str, holds: &Value) -> Value {
    let body = schema::template(cx.root, holds, cx.nearby_new_row());
    Value::Object(Map::from_iter([(word.to_owned(), body)]))
}

/// A new entry of the list at `path`, told from the others.
pub(super) fn fresh_item(cx: &FormCx, item_of: &Value, held: &[Value], path: &str) -> Value {
    let item = schema::resolve(cx.root, item_of);
    if let Some(Some(name)) = unlisted(cx, item, held, path) {
        return Value::String(name);
    }
    if let Some(fresh) = crate::does::fresh_lasting(cx, item, path) {
        return fresh;
    }
    let nearby = cx.nearby_new_row();
    let mut fresh = match schema::kind(cx.root, item) {
        SchemaKind::Union(variants) => variants
            .first()
            .map(|variant| schema::variant_template(cx.root, variant, nearby)),
        _ => None,
    }
    .unwrap_or_else(|| schema::template(cx.root, item_of, nearby));
    schema::name_newcomer(&mut fresh, held, &noun_at(path));
    fresh
}

/// A map's entries, each under its name: typed, or picked among the names a body lists when
/// `keys` says which kind of them they are.
pub(super) fn entries(
    ui: &mut Ui,
    cx: &mut FormCx,
    values: &Value,
    (keys, table): (Option<NameKind>, Option<&str>),
    map: &mut Value,
    path: &str,
) -> FormChange {
    if !map.is_object() {
        *map = Value::Object(Map::new());
    }
    let Some(held) = map.as_object_mut() else {
        return FormChange::default();
    };
    if let Some(table) = table {
        return by_thing(ui, cx, (values, table), held, path);
    }
    let names = keys.and_then(|kind| names(cx, kind, path));
    let mut changed = FormChange::default();
    let mut remove = None;
    let mut rename = None;
    for (name, entry) in held.iter_mut() {
        let at = format!("{path}/{}", locate::escape(name));
        let known = names.as_ref().map(|names| {
            let known = names.iter().find(|known| known.name == *name);
            known.map(|known| known.note.as_str())
        });
        let row = ui.horizontal_top(|ui| {
            let size = egui::vec2(NAMES, controls::CONTROL_HEIGHT);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_width(NAMES);
                match known {
                    Some(note) => {
                        let color = note.map_or(theme::DANGER, |_| theme::TEXT);
                        let label = theme::muted(name.as_str()).color(color);
                        ui.add(egui::Label::new(label).truncate())
                            .on_hover_text(note.unwrap_or("Not one the body lists"));
                    }
                    None => {
                        let id = ui.id().with(&at).with("key");
                        let typed = drafted(ui, id, name, |ui, draft| {
                            InputField::new(draft).width(NAMES).show(ui)
                        });
                        if let Some(typed) = typed.filter(|typed| !typed.is_empty()) {
                            rename = Some((name.clone(), typed));
                        }
                    }
                }
            });
            let room = (ui.available_width() - 26.0).max(60.0);
            ui.vertical(|ui| {
                ui.set_width(room);
                changed |= cx.at_entry(|cx| value(ui, cx, values, entry, &at));
                error_line(ui, cx, &at);
                error_line(ui, cx, &name_error(&at));
            });
            if controls::remove(ui, &format!("Remove {name}")).clicked() {
                remove = Some(name.clone());
            }
        });
        cx.drawn(ui, &at, landing::around(row.response.rect));
    }
    if let Some(name) = remove {
        held.remove(&name);
        changed = FormChange::at(path);
    }
    if let Some((from, to)) = rename.filter(|(from, to)| from != to) {
        let error = name_error(&format!("{path}/{}", locate::escape(&from)));
        if held.contains_key(&to) {
            cx.state
                .errors
                .insert(error, format!("{to} is already in it"));
        } else {
            cx.state.errors.remove(&error);
            *held = std::mem::take(held)
                .into_iter()
                .map(|(name, entry)| (if name == from { to.clone() } else { name }, entry))
                .collect();
            changed = FormChange::at(path);
        }
    }
    let added = match &names {
        Some(names) => unlisted_name(ui, names, held, path),
        None => {
            let called = schema::called_itself(schema::resolve(cx.root, values));
            let noun = called.map_or_else(|| noun_at(path), str::to_lowercase);
            typed_name(ui, held, (path, &noun))
        }
    };
    if let Some(name) = added {
        let fresh = schema::template(cx.root, values, cx.nearby_new_row());
        held.insert(name, fresh);
        changed = FormChange::at(path);
    }
    changed
}

/// A map's entries, each under the thing of `table` its key names.
fn by_thing(
    ui: &mut Ui,
    cx: &mut FormCx,
    (values, table): (&Value, &str),
    held: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let own = cx.terms.entries_at(path).filter(|_| cx.is_page);
    let mut changed = FormChange::default();
    let mut told = Vec::new();
    let mut remove = None;
    let mut rename = None;
    for (key, entry) in held.iter_mut() {
        let at = format!("{path}/{}", locate::escape(key));
        let mut named = key.clone();
        let mut off = Rect::NOTHING;
        let row = ui.horizontal_top(|ui| {
            let size = egui::vec2(THINGS, controls::CONTROL_HEIGHT);
            let layout = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_width(THINGS);
                if picker::row(ui, cx, table, &mut named, &format!("{at}#key")) {
                    rename = Some((key.clone(), named.clone()));
                }
            });
            let room = (ui.available_width() - 26.0).max(60.0);
            let width = values::width_of(cx.root, values).map_or(room, |width| width.min(room));
            ui.vertical(|ui| {
                changed |= cx.at_entry(|cx| match own {
                    Some(own) => (own.draws)(ui, cx, key, entry, &at),
                    None => {
                        ui.set_width(width);
                        value(ui, cx, values, entry, &at)
                    }
                });
                error_line(ui, cx, &at);
            });
            let cross =
                controls::remove(ui, &format!("Remove {}", name_in(cx.project, table, key)));
            off = cross.rect;
            if cross.clicked() {
                remove = Some(key.clone());
            }
        });
        let rect = row.response.rect;
        cx.drawn(ui, &at, landing::around(rect));
        told.push(ShownListRow {
            pointer: at,
            said: name_in(cx.project, table, key),
            rect: rect.intersect(ui.clip_rect()),
            open: None,
            marked: false,
            marks: RowMarks {
                remove: Some(off),
                ..RowMarks::default()
            },
        });
    }
    if let Some(key) = remove {
        held.shift_remove(&key);
        changed = FormChange::at(path);
    }
    if let Some((from, to)) = rename.filter(|(from, to)| from != to) {
        if held.contains_key(&to) {
            let said = format!("{} is in it already", name_in(cx.project, table, &to));
            cx.state.status.push(said);
        } else {
            *held = std::mem::take(held)
                .into_iter()
                .map(|(key, entry)| (if key == from { to.clone() } else { key }, entry))
                .collect();
            changed = FormChange::at(path);
        }
    }
    let one = short_name(table);
    let at = format!("{path}{NEW_ENTRY}");
    let (adder, picked) = picker::row_added_by_name(ui, cx, table, (path, &at), &one);
    if let Some(picked) = picked.filter(|picked| !held.contains_key(picked)) {
        let at = format!("{path}/{}", locate::escape(&picked));
        let fresh = match own {
            Some(own) => (own.fresh)(cx, &picked),
            None => schema::template(cx.root, values, cx.nearby_new_row()),
        };
        held.insert(picked, fresh);
        cx.state.adding_at(path, path);
        cx.come_to(&at);
        changed = FormChange::at(path);
    }
    if cx.is_told(ui) {
        let heading = path.rsplit('/').next().unwrap_or_default();
        shown::list(
            ui.ctx(),
            ShownList {
                pointer: path.to_owned(),
                heading: schema::title(heading),
                rows: told,
                add: Some(adder).filter(|rect| ui.clip_rect().intersects(*rect)),
            },
        );
    }
    changed
}

/// Where in a form what adds an entry to a map stands, under the map.
pub(crate) const NEW_ENTRY: &str = "/#new";

/// How wide the box is that says which thing an entry is under.
const THINGS: f32 = 250.0;
const NAMES: f32 = 112.0;

/// Where the form keeps what is wrong with the name of the entry at `at`, apart from what is wrong
/// with its value.
pub(super) fn name_error(at: &str) -> String {
    format!("{at}#name")
}

fn unlisted_name(
    ui: &mut Ui,
    names: &[NameChoice],
    held: &Map<String, Value>,
    path: &str,
) -> Option<String> {
    let left: Vec<&NameChoice> = names
        .iter()
        .filter(|name| !held.contains_key(&name.name))
        .collect();
    let mut picked = None;
    let button = list_row::adder(ui, !left.is_empty(), &schema::title(&noun_at(path)))
        .on_disabled_hover_text("Every one there is is listed");
    egui::Popup::menu(&button)
        .id(ui.id().with(path).with("new-name"))
        .show_steady(|ui| {
            ui::menu::list(320.0).show(ui, |ui| {
                for name in left {
                    let entry = ui::menu::entry(ui, &name.name).on_hover_text(&name.note);
                    if entry.clicked() {
                        picked = Some(name.name.clone());
                        ui.close();
                    }
                }
            });
        });
    picked
}

/// The name typed for a new entry of the map at `path`, one of which is called `noun`.
fn typed_name(
    ui: &mut Ui,
    held: &Map<String, Value>,
    (path, noun): (&str, &str),
) -> Option<String> {
    let id = ui.id().with(path).with("new-key");
    let mut typed = draft::draft_of(ui, id).unwrap_or_default();
    ui.horizontal(|ui| {
        let hint = format!("new {noun}");
        let field = InputField::new(&mut typed)
            .hint(&hint)
            .width(NAMES)
            .show(ui);
        if field.changed() {
            draft::set_draft(ui, id, &typed);
        }
        let confirmed = field.lost_focus() && ui.input(|i| EditorKey::Confirm.pressed(i));
        let pressed = list_row::adder(ui, !typed.is_empty(), &schema::title(noun)).clicked();
        let named = !typed.is_empty() && !held.contains_key(&typed);
        ((pressed || confirmed) && named).then(|| {
            draft::clear_draft(ui, id);
            typed.clone()
        })
    })
    .inner
}

/// The one of the forms `values` takes that `spec` is declared in, or all of them where `held` is
/// in another.
fn as_declared<'a>(
    root: &'a Value,
    values: &'a Value,
    spec: &vfx::ParamSpec,
    held: &Value,
) -> &'a Value {
    let Ok(default) = serial::json_of(&spec.default) else {
        return values;
    };
    // A value that may be worked out is of the formula's form, not of the number's in it.
    let formula = schema::alternatives(schema::non_null(root, values))
        .iter()
        .find(|form| holds_a_formula(root, form));
    let form_of = |value: &Value| match formula {
        Some(formula) if schema::fits(root, formula, value) => formula,
        _ => schema::settle(root, values, value),
    };
    let declared = form_of(&default);
    if held.is_null() || std::ptr::eq(form_of(held), declared) {
        declared
    } else {
        values
    }
}

/// The entry called `name`, shown as `label`, of a map whose names something else lists: a row
/// whether it is set or not, saying `empty` while it isn't.
pub(crate) fn entry_of(
    ui: &mut Ui,
    cx: &mut FormCx,
    values: &Value,
    (name, label): (&str, &str),
    empty: &str,
    held: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    let mut entry = held.get(name).cloned().unwrap_or(Value::Null);
    cx.empty = Some(empty.to_owned());
    let refused = cx.wrong_at(path).map(str::to_owned);
    let shown = FieldRow {
        label,
        about: None,
        state: match entry {
            Value::Null => FieldState::Empty,
            _ => FieldState::Set { off: true },
        },
        refused: refused.as_deref(),
        width: values::width_of(cx.root, values),
        room: values::room_of(cx, values),
    }
    .show(ui, |ui| changed |= value(ui, cx, values, &mut entry, path));
    cx.empty = None;
    if changed.is_some() {
        super::put(held, name, entry);
    }
    if shown.beside.act == Some(FieldAct::TakeOff) {
        held.remove(name);
        changed = FormChange::at(path);
    }
    cx.drawn(ui, path, shown.boxed);
    changed
}

/// The value of the parameter `spec` that `held` sets for `whose`, or what it is by default while
/// it sets none.
fn given_one(
    ui: &mut Ui,
    cx: &mut FormCx,
    (values, spec, whose): (&Value, &vfx::ParamSpec, &str),
    held: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let default = serial::json_of(&spec.default).unwrap_or(Value::Null);
    let set = held.get(&spec.name).cloned();
    let values = as_declared(cx.root, values, spec, set.as_ref().unwrap_or(&Value::Null));
    let stands = match &set {
        None => Standing::Inherited {
            from: format!("from the {whose}'s default"),
            off: false,
        },
        Some(_) => Standing::Changed {
            back: match super::worded(cx, values, &default) {
                Some(was) => format!("{was}, the {whose}'s default"),
                None => format!("the {whose}'s default"),
            },
        },
    };
    let label = schema::title(&spec.name);
    let mut entry = set.unwrap_or_else(|| default.clone());
    let kind = expression::kind_of_value(&default);
    let around = std::mem::replace(&mut cx.decided, kind.map(|ty| ComesTo::one_of([ty])));
    let refused = cx.wrong_at(path).map(str::to_owned);
    let mut changed = FormChange::default();
    let shown = FieldRow {
        label: &label,
        about: None,
        state: stands.state(),
        refused: refused.as_deref(),
        width: values::width_of(cx.root, values),
        room: values::room_of(cx, values),
    }
    .show(ui, |ui| changed |= value(ui, cx, values, &mut entry, path));
    cx.decided = around;
    let said = super::worded(cx, values, &entry);
    if changed.is_some() {
        super::put(held, &spec.name, entry);
    }
    if shown.beside.act == Some(FieldAct::BackToInherited) {
        cx.state.accept(path);
        held.remove(&spec.name);
        changed = FormChange::at(path);
    }
    super::report(ui, cx, (&label, &stands, path), said, &shown);
    changed
}

/// Whether `field`, the values of the parameters another file declares, holds any or could: that
/// file, named by the field of `beside` next to it, declares some.
pub(super) fn may_be_given(
    cx: &FormCx,
    (around, field): (&Value, &Value),
    beside: &Value,
    held: Option<&Value>,
) -> bool {
    let holds = held
        .and_then(Value::as_object)
        .is_some_and(|held| !held.is_empty());
    let declares = || {
        let namer = SchemaMark::ParamsOf.text_on(field)?;
        let table = schema::table_of(schema::non_null(cx.root, schema::property(around, namer)))?;
        let owner = beside.get(namer)?.as_str()?;
        Some(!declared_by(cx.project, table, owner).is_empty())
    };
    holds || declares().unwrap_or(false)
}

fn declared_by(project: &Project, table: &str, owner: &str) -> Vec<vfx::ParamSpec> {
    vfx::ParamOwner::of_table(table)
        .map(|kind| vfx::params_of(project, kind, owner))
        .unwrap_or_default()
}

/// The values of the parameters another file declares, that file named by the field beside this
/// one: every one of them there already, set or empty, and any it no longer declares said so.
pub(super) fn given(
    ui: &mut Ui,
    cx: &mut FormCx,
    around: &Value,
    field: &Value,
    beside: &Map<String, Value>,
    held: &mut Value,
    path: &str,
) -> FormChange {
    let Some(namer) = SchemaMark::ParamsOf.text_on(field) else {
        return FormChange::default();
    };
    let table = schema::table_of(schema::non_null(cx.root, schema::property(around, namer)));
    let owner = beside
        .get(namer)
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(table) = table else {
        return FormChange::default();
    };
    let declared = declared_by(cx.project, table, owner);
    if !held.is_object() {
        *held = Value::Object(Map::new());
    }
    let Some(held) = held.as_object_mut() else {
        return FormChange::default();
    };
    let mut changed = FormChange::default();
    let (SchemaKind::Map(values) | SchemaKind::Array(values)) =
        schema::kind(cx.root, schema::non_null(cx.root, field))
    else {
        return changed;
    };
    let filled = schema::marker(schema::resolve(cx.root, values)) == Some(SchemaMark::ParamFill);
    let whose = short_name(table).to_lowercase();
    for spec in &declared {
        let at = format!("{path}/{}", locate::escape(&spec.name));
        if filled {
            changed |= vfx::param_fill(ui, cx, spec, held, &at);
            error_line(ui, cx, &at);
            continue;
        }
        changed |= given_one(ui, cx, (values, spec, &whose), held, &at);
    }
    let stale: Vec<String> = held
        .keys()
        .filter(|name| !declared.iter().any(|spec| spec.name == **name))
        .cloned()
        .collect();
    for name in stale {
        ui.horizontal(|ui| {
            let owner = name_of_thing(cx.project, owner);
            field::refusal(ui, &format!("{owner} has no {name}"));
            if controls::remove(ui, &format!("Remove {name}")).clicked() {
                held.remove(&name);
                changed = FormChange::at(path);
            }
        });
    }
    changed
}

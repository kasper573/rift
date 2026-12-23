//! Lists of values: rows of a few plain fields, cards of larger things, and values by a name of
//! the designer's own or one another file gives.

use engine::core::content::serial::{self, TypeTag};
use engine::core::content::{SchemaMark, locate};
use serde_json::{Map, Value};
use ui::draft::{self, drafted};
use ui::egui::{self, Id, Rect, Ui};
use ui::field::{self, FieldAct, FieldRoom, FieldRow, FieldState};
use ui::fold::FoldCard;
use ui::input::InputField;
use ui::list_row::{self, ListRow, RowAct, RowMarks};
use ui::{chip, controls, face, glyph, theme, words};

use super::standing::name_of_thing;
use super::{FormChange, FormCx, Holding, choices, error_line, several, value, values};
use crate::body_names::{self, NameChoice, NameKind};
use crate::condition;
use crate::keymap::EditorKey;
use crate::picker;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow};
use crate::views::vfx;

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

/// The entries of `list`, each of the type `item_of` describes, and the button that adds one.
pub(super) fn items(
    ui: &mut Ui,
    cx: &mut FormCx,
    list_of: &Value,
    item_of: &Value,
    list: &mut Value,
    path: &str,
) -> FormChange {
    let item = schema::resolve(cx.root, item_of);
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
    let ordered = !SchemaMark::Unordered.is_on(list_of);
    let noun = noun_at(path);
    let id = ui.id().with(("list", path));
    let mut changed = FormChange::default();
    let mut edit = None;
    if let ItemLook::Cells = look
        && !held.is_empty()
    {
        headings(ui, cx, item, ordered);
    }
    let count = held.len();
    let mut drawn: Vec<(usize, Rect)> = Vec::new();
    let mut told: Vec<ShownListRow> = Vec::new();
    let probed = cx.is_page && shown::probed(ui.ctx());
    for (index, entry) in held.iter_mut().enumerate() {
        let entry_path = format!("{path}/{index}");
        let place = RowPlace {
            id,
            index,
            count,
            name: format!("{noun} {}", index + 1),
            ordered: ordered && count > 1,
        };
        let EntryShown {
            rect,
            edit: did,
            open,
            marks,
        } = match look {
            ItemLook::Card => entry_card(ui, cx, item, entry, &entry_path, &place, &mut changed),
            _ => entry_row(
                ui,
                cx,
                (item, look),
                entry,
                &entry_path,
                &place,
                &mut changed,
            ),
        };
        cx.drawn(ui, &entry_path, rect);
        drawn.push((index, rect));
        if probed {
            told.push(ShownListRow {
                pointer: entry_path,
                said: said_of(cx, item, entry),
                rect: rect.intersect(ui.clip_rect()),
                open,
                marked: list_row::marked(ui, id) == Some(index),
                marks,
            });
        }
        edit = edit.or(did);
        cx.say_takers(ui, &format!("{path}/{index}"));
    }
    if let Some((from, to)) = controls::dropped_row(ui, id, &drawn) {
        edit = Some(ListEdit::Move(from, to));
    }
    let addable = may_add(cx, item, held, path);
    let adder = list_row::adder(ui, addable, &schema::title(&noun))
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
    super::add_refused(ui, cx, &adder, path);
    let added = format!("{path}/{}", held.len());
    let fresh = match asked_first(cx, item_of) {
        Some(asked) => {
            let ask = adder.clicked();
            let picked = picker::asked_at(ui, cx, &adder, &asked.table, &added, ask);
            picked.map(|key| asked.answered(fresh_item(cx, item_of, held, path), key))
        }
        None => adder.clicked().then(|| fresh_item(cx, item_of, held, path)),
    };
    if let Some(fresh) = fresh {
        held.push(fresh);
        list_row::mark(ui, id, Some(held.len() - 1));
        cx.come_to(&added);
        cx.row_added(added);
        cx.state.adding_at(path, path);
        changed = FormChange::at(path);
    }
    if let Some(edit) = edit {
        let adds = matches!(edit, ListEdit::Copy(_) | ListEdit::Below(_));
        let at_hand = edit.make(held, |held| {
            addable.then(|| fresh_item(cx, item_of, held, path))
        });
        match at_hand.filter(|_| adds) {
            Some(index) => {
                let added = format!("{path}/{index}");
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
    changed
}

/// An entry of a list as it was drawn, and what was done to it.
struct EntryShown {
    rect: Rect,
    edit: Option<ListEdit>,
    /// Whether its card is open, for one drawn on a card.
    open: Option<bool>,
    marks: RowMarks,
}

/// What an entry of a list holds, in a sentence.
fn said_of(cx: &FormCx, item: &Value, entry: &Value) -> String {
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
                let fields = schema::properties(item);
                let plain = fields.iter().all(|(_, field)| is_cell(root, field));
                let few = (1..=MOST_CELLS).contains(&fields.len());
                if few && plain && schema::flattened_variants(root, item).is_empty() {
                    ItemLook::Cells
                } else {
                    ItemLook::Card
                }
            }
        }
    }
}

fn is_cell(root: &Value, field: &Value) -> bool {
    let schema = schema::non_null(root, field);
    let spreads = matches!(
        schema::marker(schema),
        Some(
            SchemaMark::Condition
                | SchemaMark::Line
                | SchemaMark::Assignment
                | SchemaMark::Place
                | SchemaMark::DayTimes
        )
    );
    let several = matches!(
        schema::kind(root, schema),
        SchemaKind::Choice(_) | SchemaKind::Array(_)
    ) && !SchemaMark::Color.is_on(schema);
    let sky = SchemaMark::SkyCondition.is_on(schema);
    Holding::of(root, field) == Holding::Row && !spreads && !several && !sky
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
        for (word, about) in schema::words_of(cx.root, item) {
            let on = held.iter().any(|held| held.as_str() == Some(&word));
            let chip = chip::toggle(ui, &schema::title(&word), on);
            let chip = match about {
                Some(about) => chip.on_hover_text(about),
                None => chip,
            };
            if chip.clicked() {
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

/// The names of the fields of a row, each over its column.
fn headings(ui: &mut Ui, cx: &FormCx, item: &Value, ordered: bool) {
    let grip = if ordered { 24.0 } else { 0.0 };
    ui.horizontal(|ui| {
        ui.add_space(7.0 + grip);
        let room = ui.available_width() - MARKS;
        ui.spacing_mut().item_spacing.x = CELL_GAP;
        for ((name, field), width) in schema::properties(item)
            .into_iter()
            .zip(cell_widths(cx.root, item, room))
        {
            let size = egui::vec2(width, 16.0);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
            let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            cell.add(egui::Label::new(face::small_faint(schema::title(name))).truncate());
            if let Some(about) = super::about(cx.root, field) {
                response.on_hover_text(about);
            }
        }
    });
}

/// The room the marks at a row's end take.
const MARKS: f32 = 51.0;
const CELL_GAP: f32 = 6.0;
const LEAST_CELL: f32 = 70.0;

/// How wide each field of a row is: as wide as its control needs, those that hold names or text
/// sharing what is left.
fn cell_widths(root: &Value, item: &Value, room: f32) -> Vec<f32> {
    let fields = schema::properties(item);
    let fixed: Vec<Option<f32>> = fields
        .iter()
        .map(|(_, field)| {
            let schema = schema::non_null(root, field);
            let number = matches!(
                schema::kind(root, schema),
                SchemaKind::Integer | SchemaKind::Number
            );
            let yes_or_no = matches!(schema::kind(root, schema), SchemaKind::Boolean);
            match () {
                () if number => values::width_of(root, field).map(|width| width.min(150.0)),
                () if yes_or_no => Some(84.0),
                () => None,
            }
        })
        .collect();
    let gaps = CELL_GAP * fields.len().saturating_sub(1) as f32;
    let taken: f32 = fixed.iter().flatten().sum();
    let sharing = fixed.iter().filter(|width| width.is_none()).count().max(1);
    let share = ((room - gaps - taken) / sharing as f32).clamp(LEAST_CELL, WIDEST_CELL);
    let whole: f32 = fixed.iter().map(|width| width.unwrap_or(share)).sum();
    let squeeze = ((room - gaps) / whole).min(1.0);
    fixed
        .into_iter()
        .map(|width| width.unwrap_or(share) * squeeze)
        .collect()
}

const WIDEST_CELL: f32 = 280.0;

fn entry_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    (item, look): (&Value, ItemLook),
    entry: &mut Value,
    entry_path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let shown = ListRow {
        list: place.id,
        index: place.index,
        name: &place.name,
        ordered: place.ordered,
        copies: true,
        kept: None,
    }
    .show(ui, |ui| {
        if look == ItemLook::Cells {
            *changed |= cells(ui, cx, item, entry, entry_path);
        } else {
            // What is left of the row is where it is pressed to have the keys.
            let room = ui.available_width() - PRESSED;
            let width = values::width_of(cx.root, item).map_or(room, |width| width.min(room));
            ui.allocate_ui_with_layout(
                egui::vec2(width, controls::CONTROL_HEIGHT),
                egui::Layout::top_down(egui::Align::Min),
                |ui| *changed |= value(ui, cx, item, entry, entry_path),
            );
        }
        error_line(ui, cx, entry_path);
    });
    let edit = match shown.act {
        Some(RowAct::Copy) => Some(ListEdit::Copy(place.index)),
        Some(RowAct::Remove) => Some(ListEdit::Remove(place.index)),
        None if shown.keys => row_keys(ui, place.id, place.index, place.count),
        None => None,
    };
    EntryShown {
        rect: shown.rect,
        edit: allowed(edit, place),
        open: None,
        marks: shown.marks,
    }
}

/// `edit`, unless the order means nothing.
fn allowed(edit: Option<ListEdit>, place: &RowPlace) -> Option<ListEdit> {
    edit.filter(|edit| match edit {
        ListEdit::Move(..) => place.ordered,
        ListEdit::Remove(_) | ListEdit::Copy(_) | ListEdit::Below(_) => true,
    })
}

fn cells(ui: &mut Ui, cx: &mut FormCx, item: &Value, entry: &mut Value, path: &str) -> FormChange {
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let mut changed = FormChange::default();
    let needed = schema::required(item);
    let widths = cell_widths(cx.root, item, ui.available_width());
    let Some(held) = entry.as_object_mut() else {
        return changed;
    };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = CELL_GAP;
        for ((name, field), width) in schema::properties(item).into_iter().zip(widths) {
            let mut cell = held.get(name).cloned().unwrap_or(Value::Null);
            let at = format!("{path}/{}", locate::escape(name));
            cx.empty = Some(
                schema::blank_words(cx.root, field)
                    .map(str::to_owned)
                    .or_else(|| super::worded(cx, field, schema::usual(field)?))
                    .or_else(|| {
                        needed
                            .contains(&name.as_str())
                            .then(|| "Choose…".to_owned())
                    })
                    .unwrap_or_default(),
            );
            let size = egui::vec2(width, controls::CONTROL_HEIGHT);
            let layout = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_width(width);
                let edited = value(ui, cx, field, &mut cell, &at);
                if edited.is_some() {
                    super::put(held, name, cell);
                    changed |= edited;
                }
            });
            cx.empty = None;
        }
    });
    for (name, _) in schema::properties(item) {
        error_line(ui, cx, &format!("{path}/{}", locate::escape(name)));
        if needed.contains(&name.as_str()) && held.get(name).is_none_or(Value::is_null) {
            let said = format!("{}: needed, the game waits for it", schema::title(name));
            field::refusal(ui, &said);
        }
    }
    changed
}

fn entry_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    entry: &mut Value,
    path: &str,
    place: &RowPlace,
    changed: &mut FormChange,
) -> EntryShown {
    let variants = schema::tagged_variants(cx.root, item);
    let kind = schema::variant_of(&variants, entry);
    let title = kind.map_or_else(
        || schema::title(&place.name),
        |variant| schema::title(&variant.tag),
    );
    let about = kind.and_then(|variant| schema::description(variant.schema));
    let sentence = sentence(cx, item, entry);
    let folds = cx.folds_at(path);
    let open = cx.state.unfolded.contains(&folds);
    let mut edit = None;
    let mut stand = RowMarks::default();
    let shown = FoldCard {
        id: place.id.with(place.index),
        title: &title,
        about: about.filter(|_| cx.room == FieldRoom::Page),
        sentence: &sentence,
        state: FieldState::Set { off: false },
        said: None,
        open,
        marked: false,
        room: cx.room,
    }
    .show(
        ui,
        |ui| edit = marks(ui, place, &mut stand),
        |ui| {
            error_line(ui, cx, path);
            *changed |= entry_fields(ui, cx, item, entry, path);
        },
    );
    if shown.turned {
        cx.state.turn(&folds, open);
    }
    let head = place.id.with(place.index).with("head");
    if ui.memory(|memory| memory.has_focus(head)) {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..egui::EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(head, filter));
        edit = edit.or_else(|| card_keys(ui, place));
    }
    EntryShown {
        rect: shown.rect,
        edit: allowed(edit, place),
        open: Some(open),
        marks: stand,
    }
}

/// The fields of an entry of a list of larger things: which of several it is first, where it is one.
fn entry_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    entry: &mut Value,
    path: &str,
) -> FormChange {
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
    let copy = glyph::button(ui, glyph::Mark::Duplicate, 16.0, theme::FAINT, &said);
    stand.copy = Some(copy.rect);
    if copy.on_hover_text(&said).clicked() {
        edit = Some(ListEdit::Copy(place.index));
    }
    let remove = controls::remove(ui, &format!("Remove {}", place.name));
    stand.remove = Some(remove.rect);
    if remove.clicked() {
        edit = Some(ListEdit::Remove(place.index));
    }
    edit
}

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
    match value {
        Value::Array(items) => {
            let of = schema::kind(cx.root, schema);
            let named: Option<Vec<String>> = match of {
                SchemaKind::Array(item) => items
                    .iter()
                    .map(|entry| super::worded(cx, item, entry))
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
        Value::Object(_) => {
            let shape = schema::settle(cx.root, schema, value);
            let reader = cx.project.reader();
            let said = schema::summary_of(cx.root, shape, value, |field| {
                let condition = reader.from_json(field).ok()?;
                Some(condition::summary(cx.project, &condition))
            });
            let mut parts = Vec::new();
            for part in said.split(" · ").filter(|part| !part.is_empty()) {
                let table = engine::core::content::table_of(part);
                let file = table.is_some_and(|table| reader.scope().files_named(table).is_some());
                parts.push(if file {
                    name_of_thing(cx.project, part)
                } else {
                    part.to_owned()
                });
            }
            words::clip(&parts.join(" · "), SENTENCE)
        }
        _ => String::new(),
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
    let kind = schema::marker(item).and_then(NameKind::of_mark)?;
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
    /// The field of the entry that names the thing: none where the entry is the name itself.
    field: Option<String>,
    pub table: String,
}

impl AskedFirst {
    /// The entry `fresh` as one of the thing at `key`.
    pub fn answered(&self, mut fresh: Value, key: String) -> Value {
        let Some(field) = &self.field else {
            return Value::String(key);
        };
        if let Some(fields) = fresh.as_object_mut() {
            fields.insert(field.clone(), Value::String(key));
        }
        fresh
    }
}

/// What a new entry of a list of `item_of` is asked for before it lands: which thing it is of,
/// on the page of what every thing of a kind starts from, where no row can wait for it as one of
/// a thing does, and the nearest thing is no better a guess for a whole kind than any other.
/// Nothing where an entry names no thing.
pub(super) fn asked_first(cx: &FormCx, item_of: &Value) -> Option<AskedFirst> {
    cx.starts.as_ref()?;
    let item = schema::resolve(cx.root, item_of);
    if let Some(table) = schema::table_of(item) {
        return Some(AskedFirst {
            field: None,
            table: table.to_owned(),
        });
    }
    let needed = schema::required(item);
    let mut named = schema::properties(item)
        .into_iter()
        .filter_map(|(name, field)| {
            let table = schema::table_of(schema::non_null(cx.root, field))?;
            needed.contains(&name.as_str()).then(|| AskedFirst {
                field: Some(name.clone()),
                table: table.to_owned(),
            })
        });
    named.next()
}

/// A new entry of the list at `path`, valid as it lands and told from the others.
pub(super) fn fresh_item(cx: &FormCx, item_of: &Value, held: &[Value], path: &str) -> Value {
    let item = schema::resolve(cx.root, item_of);
    if let Some(Some(name)) = unlisted(cx, item, held, path) {
        return Value::String(name);
    }
    let mut fresh = match schema::kind(cx.root, item) {
        SchemaKind::Union(variants) => variants
            .first()
            .map(|variant| schema::variant_template(cx.root, variant, cx.nearby())),
        _ => None,
    }
    .unwrap_or_else(|| schema::template(cx.root, item_of, cx.nearby()));
    schema::name_newcomer(&mut fresh, held, &noun_at(path));
    if cx.is_page
        && let Some(fields) = fresh.as_object_mut()
    {
        // Which one it is, only its maker knows: the row waits for it.
        for (name, field) in schema::properties(item) {
            if schema::table_of(schema::non_null(cx.root, field)).is_some() {
                fields.shift_remove(name);
            }
        }
    }
    fresh
}

/// A map's entries, each under its name: typed, or picked among the names a body lists when
/// `keys` says which kind of them they are.
pub(super) fn entries(
    ui: &mut Ui,
    cx: &mut FormCx,
    values: &Value,
    keys: Option<NameKind>,
    map: &mut Value,
    path: &str,
) -> FormChange {
    if !map.is_object() {
        *map = Value::Object(Map::new());
    }
    let Some(held) = map.as_object_mut() else {
        return FormChange::default();
    };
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
                changed |= value(ui, cx, values, entry, &at);
                error_line(ui, cx, &at);
                error_line(ui, cx, &name_error(&at));
            });
            if controls::remove(ui, &format!("Remove {name}")).clicked() {
                remove = Some(name.clone());
            }
        });
        cx.drawn(ui, &at, row.response.rect);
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
        None => typed_name(ui, held, path),
    };
    if let Some(name) = added {
        held.insert(name, schema::template(cx.root, values, cx.nearby()));
        changed = FormChange::at(path);
    }
    changed
}

const NAMES: f32 = 112.0;

/// Where the form keeps what is wrong with the name of the entry at `at`, apart from what is wrong
/// with its value.
fn name_error(at: &str) -> String {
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
        .show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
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

fn typed_name(ui: &mut Ui, held: &Map<String, Value>, path: &str) -> Option<String> {
    let id = ui.id().with(path).with("new-key");
    let mut typed = draft::draft_of(ui, id).unwrap_or_default();
    let noun = noun_at(path);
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
        let pressed = list_row::adder(ui, !typed.is_empty(), &schema::title(&noun)).clicked();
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
    let declared = schema::settle(root, values, &default);
    if held.is_null() || std::ptr::eq(schema::settle(root, values, held), declared) {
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
        room: cx.room,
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
    cx.drawn(ui, path, shown.rect);
    changed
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
    let Some(table) = table.filter(|_| !owner.is_empty()) else {
        let which = schema::title(namer).to_lowercase();
        ui.label(face::small_faint(format!("Pick its {which} first")));
        return FormChange::default();
    };
    let declared = vfx::ParamOwner::of_table(table)
        .map(|kind| vfx::params_of(cx.project, kind, owner))
        .unwrap_or_default();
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
    if declared.is_empty() {
        ui.label(face::small_faint(format!(
            "{} has nothing to set",
            name_of_thing(cx.project, owner)
        )));
    }
    for spec in &declared {
        let at = format!("{path}/{}", locate::escape(&spec.name));
        if filled {
            changed |= vfx::param_fill(ui, cx, spec, held, &at);
            error_line(ui, cx, &at);
            continue;
        }
        let label = schema::title(&spec.name);
        let entry = held.get(&spec.name).unwrap_or(&Value::Null);
        let values = as_declared(cx.root, values, spec, entry);
        changed |= entry_of(
            ui,
            cx,
            values,
            (&spec.name, &label),
            "as it has it",
            held,
            &at,
        );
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

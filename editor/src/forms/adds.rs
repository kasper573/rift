//! What a thing could have that it hasn't: what a page, an entry of a list or a part offers to add,
//! and what is added once one is picked.

use engine::core::content::{SchemaMark, default_file, locate, table_of};
use serde_json::{Map, Value};
use ui::egui::{self, Rect, Ui};
use ui::find::Sought;
use ui::menu::SteadyPopup;
use ui::{controls, form, input, list_row, menu, theme};

use super::lists::{self, AskedFirst};
use super::{FieldOf, FormChange, FormCx, Holding, PageTerms, called, plain_pointer, values};
use crate::keymap::EditorKey;
use crate::picker;
use crate::schema::{self, SchemaKind};
use crate::shown;

/// What the fields drawn so far lack.
#[derive(Default)]
pub(crate) struct PageAdds {
    parts: Vec<AbsentPart>,
    /// The parts the fields being drawn stand in, the outermost first.
    within: Vec<String>,
}

impl FormCx<'_> {
    /// Draws with `add`, and gives what the fields it draws lack, of whatever part, but for what an
    /// entry of a list lacks: only the entry itself can say which is meant.
    pub(crate) fn lacking<R>(&mut self, add: impl FnOnce(&mut Self) -> R) -> (R, Vec<AbsentPart>) {
        let around = self.adds.replace(PageAdds::default());
        let made = add(self);
        let lacks = std::mem::replace(&mut self.adds, around);
        (made, lacks.unwrap_or_default().parts)
    }

    /// Draws with `add` an entry of a list or of a map, which is offered what it lacks where it
    /// stands.
    pub(super) fn at_entry<R>(&mut self, add: impl FnOnce(&mut Self) -> R) -> R {
        let around = self.adds.take();
        let made = add(self);
        self.adds = around;
        made
    }

    /// Draws with `add` what stands in the part called `title`.
    pub(super) fn in_part<R>(&mut self, title: &str, add: impl FnOnce(&mut Self) -> R) -> R {
        if let Some(adds) = &mut self.adds {
            adds.within.push(title.to_owned());
        }
        self.within += 1;
        let made = add(self);
        self.within -= 1;
        if let Some(adds) = &mut self.adds {
            adds.within.pop();
        }
        made
    }
}

/// Has what the fields at `path` of the thing lack be offered: by whoever draws the page or the
/// entry they are of, or else here.
pub(crate) fn offer(
    ui: &mut Ui,
    cx: &mut FormCx,
    mut absent: Vec<AbsentPart>,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let category = cx.category;
    if let Some(adds) = &mut cx.adds {
        for part in &mut absent {
            part.category = part.category.or(category);
            let titles = adds.within.iter().map(String::as_str);
            part.title = titles
                .chain([part.title.as_str()])
                .collect::<Vec<_>>()
                .join(" › ");
        }
        adds.parts.extend(absent);
        return FormChange::default();
    }
    if absent.is_empty() {
        return FormChange::default();
    }
    let button = list_row::adder(ui, true, "Add");
    adder(ui, cx, &button, &absent, (value, path))
}

/// The list `button` opens of the parts `absent` of `value`, which stands at `path`, and what is
/// picked in it added.
pub(crate) fn adder(
    ui: &mut Ui,
    cx: &mut FormCx,
    button: &egui::Response,
    absent: &[AbsentPart],
    (value, path): (&mut Value, &str),
) -> FormChange {
    add_refused(ui, cx, button, path);
    let mut picked = None;
    egui::Popup::from_toggle_button_response(button)
        .id(adder_id(ui, path))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::BOTTOM_END)
        .width(ADDS_WIDTH)
        .show_steady(|ui| picked = adds(ui, absent));
    add_part(ui, cx, button, absent, picked, (value, path))
}

/// The button that adds one of `absent` to what is drawn under `corner`, the top right of it, where
/// it stays as that scrolls: by its key too, whose list then opens from it. None where there is
/// nothing left to add.
pub(crate) fn corner_button(
    ui: &mut Ui,
    corner: egui::Pos2,
    absent: &[AbsentPart],
    path: &str,
) -> Option<(Ui, egui::Response)> {
    if absent.is_empty() {
        return None;
    }
    let size = egui::vec2(CORNER, controls::CONTROL_HEIGHT);
    let room = Rect::from_min_size(egui::pos2(corner.x - size.x, corner.y), size);
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    let there = egui::UiBuilder::new()
        .id_salt(("adds to", path))
        .max_rect(room)
        .layout(from_right);
    let mut there = ui.new_child(there);
    let key = EditorKey::AddPart;
    let button = controls::keyed(&mut there, ADD, Some(&key.cap()), true);
    let free = there.is_enabled() && there.memory(|memory| memory.top_modal_layer().is_none());
    if free && there.input_mut(|input| key.consume(input)) {
        egui::Popup::toggle_id(there.ctx(), adder_id(&there, path));
    }
    shown::thing(ui.ctx(), |thing| thing.add = Some(button.rect));
    Some((there, button))
}

const CORNER: f32 = 200.0;
const ADD: &str = "+ Add";

pub(crate) fn beside_adder(ui: &mut Ui, said: impl FnOnce(&mut Ui)) -> egui::Pos2 {
    let room = ui.available_rect_before_wrap();
    let button = controls::keyed_width(ui, ADD, Some(&EditorKey::AddPart.cap()));
    let right = room.right() - button - ui.spacing().item_spacing.x;
    let left = room.with_max_x(right.max(room.left()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
        ui.set_min_height(controls::CONTROL_HEIGHT);
        said(ui);
    });
    room.right_top()
}

/// The list of what can be added to what stands at `path`, by the `ui` that opens it.
pub(crate) fn adder_id(ui: &Ui, path: &str) -> egui::Id {
    ui.id().with(path).with("add")
}

/// Where on the line of its title an entry of a list has what adds to it: the room is kept from
/// the pass its fields were first found to lack something.
pub(crate) struct EntryAdder {
    id: egui::Id,
    room: Option<Rect>,
}

impl EntryAdder {
    pub fn new(id: egui::Id) -> EntryAdder {
        EntryAdder {
            id: id.with("adder"),
            room: None,
        }
    }

    /// Keeps the room, on the line `ui` draws.
    pub fn keep(&mut self, ui: &mut Ui) {
        let known: Option<f32> = ui.data(|data| data.get_temp(self.id));
        self.room = known.map(|width| {
            let size = egui::vec2(width, controls::CONTROL_HEIGHT);
            ui.allocate_exact_size(size, egui::Sense::hover()).0
        });
    }

    /// Draws the button in the room kept, where the entry `value` at `path` lacks any of `absent`.
    pub fn show(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        absent: &[AbsentPart],
        (value, path): (&mut Value, &str),
    ) -> FormChange {
        if absent.is_empty() {
            if self.room.is_some() {
                ui.data_mut(|data| data.remove::<f32>(self.id));
                ui.ctx().request_discard("an entry has all it can have");
            }
            return FormChange::default();
        }
        let room = self.room.unwrap_or(Rect::from_min_size(
            ui.min_rect().right_top(),
            egui::vec2(FIRST_GUESS, controls::CONTROL_HEIGHT),
        ));
        let line = egui::Layout::left_to_right(egui::Align::Center);
        let there = egui::UiBuilder::new()
            .id(self.id)
            .max_rect(room)
            .layout(line);
        let mut there = ui.new_child(there);
        if self.room.is_none() {
            there.set_invisible();
        }
        let button = list_row::adder(&mut there, true, "Add");
        let width = button.rect.width();
        if self
            .room
            .is_none_or(|room| (room.width() - width).abs() > 0.5)
        {
            ui.data_mut(|data| data.insert_temp(self.id, width));
            ui.ctx().request_discard("an entry can have more");
        }
        adder(&mut there, cx, &button, absent, (value, path))
    }
}

const FIRST_GUESS: f32 = 60.0;

/// A part a thing hasn't, which it could have.
pub(crate) struct AbsentPart {
    pub(super) name: String,
    /// What the part is called, after the parts it stands in.
    pub title: String,
    /// The category of the page it goes into.
    pub category: Option<&'static str>,
    pub(super) fresh: Value,
    /// Every word it may be, where it is one of a few.
    pub(super) others: Vec<Value>,
    /// Whether it is there and empty until it is given its first entry.
    pub(super) begins_empty: bool,
    /// What else the thing is given with it.
    pub(super) with: Vec<(&'static str, Value)>,
    pub(super) path: String,
    /// What its first entry is asked for before the part lands, where it is a list that asks.
    pub(super) asks: Option<AskedFirst>,
    pub(super) lands: Option<usize>,
    /// The box of its first entry that waits for the thing the entry is of, where one does.
    pub(super) waits: Option<String>,
}

impl AbsentPart {
    /// The part called `title` at `path`, which the page shows empty until it is given something.
    pub(super) fn brought(title: &str, path: String) -> AbsentPart {
        AbsentPart {
            name: path.rsplit('/').next().unwrap_or_default().to_owned(),
            title: title.to_owned(),
            category: None,
            fresh: Value::Null,
            others: Vec::new(),
            begins_empty: true,
            with: Vec::new(),
            path,
            asks: None,
            lands: None,
            waits: None,
        }
    }

    pub(crate) fn one_more(
        title: &str,
        (path, count): (String, usize),
        (field, table): (&str, &str),
    ) -> AbsentPart {
        AbsentPart {
            fresh: Value::Array(vec![Value::Object(Map::new())]),
            begins_empty: false,
            asks: Some(AskedFirst::naming(field, table)),
            lands: Some(count),
            ..AbsentPart::brought(title, path)
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// What it may begin as, the likeliest first.
    pub(crate) fn starts(&self) -> Vec<Value> {
        let others = self.others.iter().filter(|other| **other != self.fresh);
        std::iter::once(&self.fresh)
            .chain(others)
            .cloned()
            .collect()
    }

    pub(crate) fn begin_as(&mut self, start: Value) {
        self.fresh = start;
    }
}

/// `fresh`, what a thing begins with at `path`, with each value its kind's default file has there.
fn over_default(cx: &FormCx, mut fresh: Value, path: &str) -> Value {
    let Some(fields) = fresh.as_object_mut().filter(|fields| !fields.is_empty()) else {
        return fresh;
    };
    let table = cx.row_table.as_deref();
    let default = table.and_then(|table| cx.project.files.json(&default_file(table)));
    let given = default.as_ref().and_then(|default| default.pointer(path));
    for (name, value) in given.and_then(Value::as_object).into_iter().flatten() {
        fields.insert(name.clone(), value.clone());
    }
    fresh
}

pub(super) fn absent_part(
    cx: &FormCx,
    field: FieldOf,
    holding: Holding,
    path: String,
    terms: &PageTerms,
) -> AbsentPart {
    let held = schema::non_null(cx.root, field.schema);
    let start = SchemaMark::Start.on(field.schema);
    let mut asks = None;
    let mut waits = None;
    let fresh = match schema::kind(cx.root, held) {
        _ if let Some(begins) = cx.terms.begins.get(&path) => begins.clone(),
        _ if let Some(start) = start => start.clone(),
        SchemaKind::Array(items) if holding == Holding::List => {
            asks = lists::asked_first(cx, items, &path);
            let first = lists::fresh_item(cx, items, &[], &path);
            // One asked which it is of has nothing left to wait for.
            if asks.is_none() {
                waits = lists::waiting_box(cx.root, items, &first, &format!("{path}/0"));
            }
            Value::Array(vec![first])
        }
        SchemaKind::Map(_) => Value::Object(Map::new()),
        _ => {
            let template = schema::template(cx.root, held, cx.nearby());
            let least = SchemaMark::Least.on(field.schema);
            let below = |least: &&Value| template.as_f64() < least.as_f64();
            least
                .filter(|_| template.is_number())
                .filter(below)
                .cloned()
                .unwrap_or(template)
        }
    };
    let fresh = over_default(cx, fresh, &path);
    let begins_empty = holding == Holding::Map
        || terms.begin_empty.contains(&field.name)
        || values::waits_to_be_typed(cx.root, field.schema)
        || fresh.as_array().is_some_and(Vec::is_empty);
    AbsentPart {
        name: field.name.to_owned(),
        title: called(terms, field),
        category: None,
        fresh,
        others: schema::words_of(cx.root, held)
            .into_iter()
            .map(Value::String)
            .collect(),
        begins_empty,
        with: Vec::new(),
        path,
        asks,
        lands: None,
        waits,
    }
}

impl AbsentPart {
    /// Where the first entry of the part lands, when it is a list.
    fn first_entry(&self) -> String {
        format!("{}/{}", self.path, self.lands.unwrap_or_default())
    }
}

/// The object within `value`, which stands at `path`, that is to hold the part at `at`: made where
/// nothing states it yet.
fn object_around<'v>(value: &'v mut Value, path: &str, at: &str) -> Option<&'v mut Value> {
    let (around, _) = at.rsplit_once('/')?;
    let within = plain_pointer(around.strip_prefix(path)?);
    let mut object = value;
    for segment in within.split('/').skip(1) {
        let segment = locate::unescape(segment);
        object = match object {
            Value::Array(entries) => entries.get_mut(segment.parse::<usize>().ok()?)?,
            held => {
                if !held.is_object() {
                    *held = Value::Object(Map::new());
                }
                held.as_object_mut()?.entry(segment).or_insert(Value::Null)
            }
        };
    }
    if !object.is_object() {
        *object = Value::Object(Map::new());
    }
    Some(object)
}

/// Gives `value`, which stands at `path`, the one of `parts` that was `picked` in the list `opener` opens, with only what
/// the part can't be without: at once, or, where its first entry is asked which thing it is of,
/// once one is picked in the list that opens there for it.
fn add_part(
    ui: &mut Ui,
    cx: &mut FormCx,
    opener: &egui::Response,
    parts: &[AbsentPart],
    picked: Option<usize>,
    (value, path): (&mut Value, &str),
) -> FormChange {
    let mut changed = FormChange::default();
    for (index, part) in parts.iter().enumerate() {
        let picked = picked == Some(index);
        let Some(asks) = &part.asks else {
            if picked {
                let fresh = fitting(cx, part.fresh.clone(), &part.path);
                changed |= put_part(cx, part, fresh, (value, path));
            }
            continue;
        };
        let first = part.first_entry();
        let named = part.lands.and_then(|_| asks.own_field());
        let named = named.map_or(first.clone(), |field| format!("{first}/{field}"));
        let answer = asks.ask(ui, cx, opener, &named, picked);
        if let Some((answer, entries)) = answer.zip(part.fresh.as_array()) {
            let entries = entries.iter().cloned();
            let whole = entries.map(|entry| asks.answered(entry, &answer));
            changed |= put_part(cx, part, Value::Array(whole.collect()), (value, path));
        }
    }
    changed
}

/// `fresh`, what a part begins with at `path`, naming the nearest thing that suits its place
/// wherever the one it names doesn't.
fn fitting(cx: &FormCx, mut fresh: Value, path: &str) -> Value {
    let fit = |named: &mut Value, at: &str| {
        let Some(key) = named.as_str() else {
            return;
        };
        let Some(table) = table_of(key) else {
            return;
        };
        let suits = |key: &str| picker::suits(cx, table, at, key);
        if suits(key) {
            return;
        }
        if let Some(other) = cx.nearby().content_that(table, suits) {
            *named = other.into();
        }
    };
    match &mut fresh {
        Value::Object(fields) => {
            for (name, named) in fields {
                fit(named, &format!("{path}/{}", locate::escape(name)));
            }
        }
        one => fit(one, path),
    }
    fresh
}

/// Says beside `adder`, the adder of the object or the list at `path`, why what it was last asked
/// for couldn't be added: until something else is done there, or the adder is pressed again.
pub(crate) fn add_refused(ui: &mut Ui, cx: &mut FormCx, adder: &egui::Response, path: &str) {
    if adder.clicked() {
        cx.state.add_refused = None;
    }
    if let Some(refused) = &mut cx.state.add_refused
        && refused.adder == path
    {
        let said = ui.colored_label(theme::DANGER, &refused.reason);
        refused.sight.drawn(ui, said.rect.union(adder.rect));
    }
}

/// Gives `value`, which stands at `path`, the part `absent`, begun as `fresh`.
fn put_part(
    cx: &mut FormCx,
    absent: &AbsentPart,
    fresh: Value,
    (value, path): (&mut Value, &str),
) -> FormChange {
    let around = object_around(value, path, &absent.path);
    let Some(fields) = around.and_then(Value::as_object_mut) else {
        return FormChange::default();
    };
    cx.state.adding_at(&absent.path, path);
    let folds = cx.folds_at(&absent.path);
    let is_empty = |value: &Value| value.as_array().is_some_and(Vec::is_empty);
    let held = fields.get(&absent.name);
    let begins = held.is_some_and(is_empty) && !is_empty(&absent.fresh);
    let joins = absent.lands.is_some_and(|lands| lands > 0);
    let lies_under = held.is_some() && !begins && !joins && absent.with.is_empty();
    if lies_under || absent.begins_empty {
        cx.state.brought.insert(folds);
        cx.come_to(&absent.path);
        return FormChange::default();
    }
    cx.state.folded.remove(&folds);
    if fresh.as_object().is_some_and(Map::is_empty) {
        cx.state.unfolded.insert(folds);
    }
    // A list is added for the entry it begins with.
    let begun = fresh.as_array().is_some_and(|entries| !entries.is_empty());
    match (fields.get_mut(&absent.name), fresh) {
        (Some(Value::Array(held)), Value::Array(more)) if joins => held.extend(more),
        (_, fresh) => {
            fields.insert(absent.name.clone(), fresh);
        }
    }
    for (name, value) in &absent.with {
        fields.insert((*name).to_owned(), value.clone());
    }
    if let Some(waits) = &absent.waits {
        cx.open_waiting(&absent.first_entry(), waits.clone());
    }
    if begun {
        let first = absent.first_entry();
        let folds = cx.folds_at(&first);
        cx.state.unfolded.insert(folds);
        cx.come_to(&first);
    } else {
        cx.come_to(&absent.path);
    }
    FormChange::at(&absent.path)
}

const ADDS_WIDTH: f32 = 320.0;

/// Which of `parts`, what the thing hasn't, is picked to be added, found by typing.
fn adds(ui: &mut Ui, parts: &[AbsentPart]) -> Option<usize> {
    use ui::draft::{clear_draft, draft_of, set_draft};

    let id = ui.id().with("adds");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Filter");
    if search.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &search);
    let sought = Sought::of(&typed);
    let confirmed = ui.input(|i| EditorKey::Confirm.pressed(i));
    let mut picked = None;
    let found = sought.best_first(parts.iter().map(|part| part.title.as_str()));
    let first = found.first().copied();
    menu::list(ADDS_HEIGHT).show(ui, |ui| {
        for index in &found {
            let part = &parts[*index];
            let lit = first == Some(*index) && !sought.is_nothing();
            let category = part.category.filter(|category| *category != part.title);
            if menu::line_into(ui, &part.title, category.unwrap_or_default(), lit).clicked() {
                picked = Some(*index);
            }
        }
        if found.is_empty() {
            form::hint(ui, "Nothing of that name can be added");
        }
    });
    if picked.is_none() && confirmed {
        picked = first;
    }
    if picked.is_some() {
        clear_draft(ui, id);
        ui.close();
    }
    picked
}

const ADDS_HEIGHT: f32 = 380.0;

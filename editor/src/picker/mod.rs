//! The picker: how every reference is given what it names. A box holds one [`PickedKey`] and draws
//! it as a chip; pressing the chip opens the list of what a [`PickSource`] offers: first what makes
//! a new one, then the ones used last, then all of them by group. Typing narrows it. What is
//! dragged from a list onto the chip is taken as well, where it fits.

pub mod assets;
pub(crate) mod base;
mod headings;
mod homes;
mod letters;
pub mod rows;

pub use self::assets::AssetSource;
pub use self::rows::RowSource;
pub(crate) use self::rows::suits;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ui::chip;
use ui::controls;
use ui::drag;
use ui::egui;
use ui::face::{self, TextRole};
use ui::ink;
use ui::menu;
use ui::theme;
use ui::words;

use engine::core::content::{AssetKind, ContentFile, ContentId, STARTER_DIR, table_of};
use ui::egui::{Align, Color32, Layout, Rect, Sense, Stroke, Ui, Vec2};
use ui::glyph::{self, Mark};

use crate::forms::{self, FormAction, FormCx, plain_pointer};
use crate::icons::{self, IconTone, KindIcon};
use crate::keymap::EditorKey;
use crate::lists;
use crate::memories::HomeOffer;
use crate::names::{self, title_of_file};
use crate::rules::{self, ListHome};
use crate::schema;
use crate::shown::{self, ShownPicker, ShownPickerRow};
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::find::Sought;
use ui::input;
use ui::menu::SteadyPopup;

/// What a picker field holds: a key within a category (a row's key within its table, a file's
/// path within its kind).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PickedKey {
    pub category: String,
    pub key: String,
}

impl PickedKey {
    pub fn new(category: impl Into<String>, key: impl Into<String>) -> PickedKey {
        PickedKey {
            category: category.into(),
            key: key.into(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }
}

/// The things picked last for the boxes of each kind, the latest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LastUsed(BTreeMap<String, Vec<String>>);

impl LastUsed {
    const KEPT: usize = 5;

    pub(crate) fn of(&self, kind: &str) -> &[String] {
        self.0.get(kind).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn used(&mut self, kind: &str, key: &str) {
        let used = self.0.entry(kind.to_owned()).or_default();
        used.retain(|known| known != key);
        used.insert(0, key.to_owned());
        used.truncate(LastUsed::KEPT);
    }
}

/// Something carried out of a browser by the pointer; a picker field takes it when its source
/// accepts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dragged {
    Row { table: String, key: String },
    Asset(String),
}

impl Dragged {
    pub fn label(&self) -> String {
        match self {
            Dragged::Row { key: path, .. } | Dragged::Asset(path) => title_of_file(path),
        }
    }
}

/// A chip over the list that narrows it to one of several kinds.
#[derive(Clone)]
pub struct PickerCategory {
    pub id: String,
    pub label: String,
}

/// One thing a source offers.
#[derive(Clone)]
pub struct PickerCandidate {
    pub pick: PickedKey,
    /// What it is called.
    pub name: String,
    /// The folder it lies in, whose group it stands in.
    pub folder: String,
    /// What stands at the end of its line.
    pub note: Option<String>,
}

/// The first line of the list: what makes the thing picked there and then.
pub(crate) struct PickerNew {
    pub label: String,
    /// What choosing it answers: nothing while what it is called is still to be typed, which leaves
    /// the list open.
    pub gives: Option<Chosen>,
}

/// What a source offers under lists that a designer made, in their order.
pub(crate) struct PickedLists {
    /// The lists, each by what its things have for their folder, with what it is called.
    pub groups: Vec<(String, String)>,
    pub candidates: Vec<PickerCandidate>,
    /// The lists a new one may go into, the one it goes into unless another is picked first.
    pub homes: Vec<HomeOffer>,
}

/// What a picker field lists, how it shows a pick, and what it takes by drop.
pub(crate) trait PickSource {
    /// What the things picked last are kept under: the kind the field takes.
    fn kind(&self) -> &str;
    /// What one of the things listed is called.
    fn one(&self) -> String;
    /// What the field says while it holds nothing.
    fn invites(&self) -> String {
        ui::field::CHOOSE.to_owned()
    }
    /// The kinds listed together, where there are several.
    fn categories(&self) -> Vec<PickerCategory> {
        Vec::new()
    }
    /// What fits the field.
    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate>;
    /// Whether a pick stands before all others, whatever it is called.
    fn comes_first(&self, _pick: &PickedKey) -> bool {
        false
    }
    /// What fits the field where it stands in lists of a designer's making rather than in groups.
    fn lists(&self, _cx: &FormCx) -> Option<PickedLists> {
        None
    }
    /// What makes a new one called what was `typed`, linked where the field is: none where the
    /// field can take no new one.
    fn news(&self, cx: &FormCx, typed: &str) -> Option<PickerNew>;
    /// The pick a dragged thing becomes on this field, or why the field refuses it.
    fn accepts(&self, cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String>;
    /// What a pick is called on the chip that shows it.
    fn named(&self, cx: &FormCx, pick: &PickedKey) -> String;
    /// What stands for a pick that has no picture.
    fn icon(&self, pick: &PickedKey) -> KindIcon;
    /// The action behind the arrow button beside a held pick.
    fn opens(&self, _pick: &PickedKey) -> Option<FormAction> {
        None
    }
}

pub fn row(ui: &mut Ui, cx: &mut FormCx, table: &str, key: &mut String, path: &str) -> bool {
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = field(ui, cx, &RowSource::table(table, path), &mut pick, path);
    if changed {
        *key = pick.key;
    }
    changed
}

/// The same as wide as what it names, up to the room there is, and with no arrow to its page: it may
/// hold one of `words` too, each with what it is called, or one of `inputs`.
pub(crate) fn fitted_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, words, inputs): (&str, Vec<(String, String)>, Vec<String>),
    key: &mut String,
    path: &str,
) -> bool {
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = picked_in_chip(
        ui,
        cx,
        &RowSource::table(table, path)
            .or_words(words)
            .or_inputs(inputs),
        &mut pick,
        path,
        true,
    );
    if changed {
        *key = pick.key;
    }
    changed
}

/// The same where the value may be of any of several `tables`, a new one made here being of the
/// first.
pub(crate) fn row_of_either(
    ui: &mut Ui,
    cx: &mut FormCx,
    tables: &[&str],
    key: &mut String,
    path: &str,
) -> bool {
    let table = table_of(key)
        .or(tables.first().copied())
        .unwrap_or_default();
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = field(ui, cx, &RowSource::tables(tables, path), &mut pick, path);
    if changed {
        *key = pick.key;
    }
    changed
}

/// The same where the value may be one of a few `words` besides, each with what it is called.
pub(crate) fn row_or_word(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, words): (&str, Vec<(String, String)>),
    key: &mut String,
    path: &str,
) -> bool {
    let source = RowSource::table(table, path).or_words(words);
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = field(ui, cx, &source, &mut pick, path);
    if changed {
        *key = pick.key;
    }
    changed
}

/// The same where the value may be one of the `inputs` that name a thing of `table`.
pub(crate) fn row_or_input(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, inputs): (&str, &[&str]),
    key: &mut String,
    path: &str,
) -> bool {
    let source = RowSource::table(table, path)
        .or_inputs(inputs.iter().map(|&name| name.to_owned()).collect());
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = field(ui, cx, &source, &mut pick, path);
    if changed {
        *key = pick.key;
    }
    changed
}

/// A field picking the heading a thing of `table`, which holds it at `pointer`, is listed under:
/// one others of its kind are under already, or a new one.
pub(crate) fn heading(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, pointer): (&'static str, &'static str),
    heading: &mut String,
    path: &str,
) -> bool {
    let mut pick = PickedKey::new(table, heading.as_str());
    let source = headings::HeadingSource::of(table, pointer);
    let changed = field(ui, cx, &source, &mut pick, path);
    if changed {
        *heading = pick.key;
    }
    changed
}

/// The same among the files there are: no new one is made from it.
pub(crate) fn known_row_or_word(
    ui: &mut Ui,
    cx: &mut FormCx,
    (table, words): (&str, Vec<(String, String)>),
    key: &mut String,
    path: &str,
) -> bool {
    let source = RowSource::table(table, path).or_words(words).known();
    let mut pick = PickedKey::new(table, key.as_str());
    let changed = field(ui, cx, &source, &mut pick, path);
    if changed {
        *key = pick.key;
    }
    changed
}

/// A field picking the file of `Row` that `id` names, among the files as they stand now.
pub fn content<Row: ContentFile>(
    ui: &mut Ui,
    cx: &mut FormCx,
    id: &mut ContentId<Row>,
    path: &str,
) -> bool {
    let mut held = Some(*id);
    let picked = maybe_content(ui, cx, &mut held, path);
    match held {
        Some(new) if picked => {
            *id = new;
            true
        }
        _ => false,
    }
}

/// A field picking the file of `Row` that `id` names, or none.
pub(crate) fn maybe_content<Row: ContentFile>(
    ui: &mut Ui,
    cx: &mut FormCx,
    id: &mut Option<ContentId<Row>>,
    path: &str,
) -> bool {
    let reader = cx.project.reader();
    let mut key = id
        .and_then(|id| reader.path_of(id))
        .unwrap_or_default()
        .to_owned();
    if !row(ui, cx, Row::TABLE, &mut key, path) {
        return false;
    }
    let picked = (!key.is_empty())
        .then(|| reader.id_of::<Row>(&key))
        .flatten();
    if picked.is_none() && !key.is_empty() {
        return false;
    }
    *id = picked;
    true
}

/// The same among the files there are: no new one is made from it.
pub(crate) fn known_content<Row: ContentFile>(
    ui: &mut Ui,
    cx: &mut FormCx,
    id: &mut Option<ContentId<Row>>,
    path: &str,
) {
    let reader = cx.project.reader();
    let held = id.and_then(|id| reader.path_of(id)).unwrap_or_default();
    let mut pick = PickedKey::new(Row::TABLE, held);
    let source = RowSource::table(Row::TABLE, path).known();
    if field(ui, cx, &source, &mut pick, path) {
        *id = reader.id_of::<Row>(&pick.key).or(*id);
    }
}

/// A field that holds nothing itself, each pick from `table` being one more of a list: the file
/// picked, when one just was.
pub(crate) fn row_added(ui: &mut Ui, cx: &mut FormCx, table: &str, path: &str) -> Option<String> {
    let mut pick = PickedKey::new(table, "");
    let source = RowSource::table(table, path).adding();
    let picked = field(ui, cx, &source, &mut pick, path) && !pick.is_empty();
    picked.then_some(pick.key)
}

/// Asks at `opener` which of what `source` offers the entry being added at `path` is of, from the
/// frame after `ask` says to: what was picked, when it just was.
pub(crate) fn asked_of(
    ui: &mut Ui,
    cx: &mut FormCx,
    opener: &egui::Response,
    source: &dyn PickSource,
    path: &str,
    ask: bool,
) -> Option<PickedKey> {
    let id = ui.id().with(path).with("picker");
    let held = PickedKey::new(source.kind(), "");
    let shown = egui::Popup::from_response(opener)
        .id(id)
        .open_memory(None)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(WIDTH)
        .show_steady(|ui| choose(ui, cx, source, &held, path, id));
    // Opened after it was drawn, the list first shows in the next frame: the press or the key
    // that asked is neither a press outside it nor its answer.
    if ask {
        egui::Popup::open_id(ui.ctx(), id);
    }
    match shown?.inner? {
        Chosen::Pick(picked) => Some(picked),
        Chosen::New(_) => None,
    }
}

/// The button that ends a list, named `one`, each pick from `table` being one more of it: where
/// it stands, and the file picked when one just was. Why the list at `list` took none is told
/// beside it.
pub(crate) fn row_added_by_name(
    ui: &mut Ui,
    cx: &mut FormCx,
    table: &str,
    (list, path): (&str, &str),
    one: &str,
) -> (Rect, Option<String>) {
    let id = ui.id().with(path).with("picker");
    let source = RowSource::table(table, path).adding();
    wrap_for(ui, one, ADDED);
    let button = ui::list_row::adder(ui, true, one);
    if std::mem::take(&mut cx.autofocus) {
        egui::Popup::open_id(ui.ctx(), id);
    }
    let held = PickedKey::new(table, "");
    let shown = egui::Popup::from_toggle_button_response(&button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(WIDTH)
        .show_steady(|ui| choose(ui, cx, &source, &held, path, id));
    let picked = match shown.and_then(|shown| shown.inner) {
        Some(Chosen::Pick(picked)) => Some(picked.key),
        Some(Chosen::New(action)) => {
            cx.actions.push(action);
            None
        }
        None => None,
    };
    forms::add_refused(ui, cx, &button, list);
    (button.rect, picked)
}

/// A thing named among others, with what takes it off.
pub(crate) struct NamedThing {
    pub rect: Rect,
    pub opens: egui::Response,
    pub off: egui::Response,
}

/// The thing of `table` that goes by `key` with its picture, which a press opens, its name cut short
/// where the row has no room for it.
pub(crate) fn named(ui: &mut Ui, cx: &mut FormCx, table: &str, key: &str) -> NamedThing {
    let source = RowSource::table(table, "");
    let pick = PickedKey::new(table, key);
    let name = source.named(cx, &pick);
    wrap_for(ui, &name, NAMED);
    let shown = input::frame().show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.horizontal(|ui| {
            ui.set_height(input::ROW_HEIGHT);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            let mut unlimited = u32::MAX;
            face(ui, cx, &source, &pick, rect, &mut unlimited);
            let words = egui::Label::new(face::body(&name))
                .selectable(false)
                .sense(Sense::click());
            let room = (ui.available_width() - TAKEN_OFF).max(0.0);
            let opens = ui
                .scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(words.truncate())
                })
                .inner
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Open {name}"));
            (opens, controls::remove(ui, &format!("Take {name} off")))
        })
        .inner
    });
    let (opens, off) = shown.inner;
    NamedThing {
        rect: shown.response.rect,
        opens,
        off,
    }
}

/// Goes on to the next line of a wrapped row where `words` and the `beside` of them don't fit on
/// this one.
fn wrap_for(ui: &mut Ui, words: &str, beside: f32) {
    let font = face::TextRole::Body.font_id();
    let words = ui
        .painter()
        .layout_no_wrap(words.to_owned(), font, egui::Color32::BLACK);
    wrap_before(ui, words.size().x + beside);
}

/// Goes on to the next line of a wrapped row where what comes next, `width` wide, doesn't fit on
/// this one: a frame is laid out before its width is known, so none wraps by itself.
pub(crate) fn wrap_before(ui: &mut Ui, width: f32) {
    let begun = ui.cursor().left() > ui.max_rect().left() + 1.0;
    if begun && ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
}

/// The room a named thing's picture, its cross and its frame take beside its name.
const NAMED: f32 = 66.0;
/// The room the cross of a named thing takes after its name.
const TAKEN_OFF: f32 = 24.0;
/// The room the plus before what adds one takes.
const ADDED: f32 = 24.0;

pub(crate) fn asset_of(
    ui: &mut Ui,
    cx: &mut FormCx,
    kind: AssetKind,
    file: &mut String,
    path: &str,
) -> bool {
    let mut pick = PickedKey::new(<&str>::from(kind), file.as_str());
    let changed = field(ui, cx, &AssetSource::of(kind, path), &mut pick, path);
    if changed {
        *file = pick.key;
    }
    changed
}

pub(crate) fn letters_of(ui: &mut Ui, cx: &mut FormCx, folder: &mut String, path: &str) -> bool {
    let source = letters::LettersSource::at(path);
    let mut pick = PickedKey::new(source.kind(), folder.as_str());
    let changed = field(ui, cx, &source, &mut pick, path);
    if changed {
        *folder = pick.key;
    }
    changed
}

/// The field itself: the chip, the arrow button, the drop target and the popover. In a cell it is
/// as wide as what it names, elsewhere as wide as the room.
pub fn field(
    ui: &mut Ui,
    cx: &mut FormCx,
    source: &dyn PickSource,
    pick: &mut PickedKey,
    path: &str,
) -> bool {
    if cx.in_a_cell {
        return ui
            .horizontal(|ui| {
                let room = ui.available_width() - ARROW - ui.spacing().item_spacing.x;
                let chip = ui.scope(|ui| {
                    ui.set_max_width(room.max(0.0));
                    picked_in_chip(ui, cx, source, pick, path, true)
                });
                arrow(ui, cx, source, pick);
                chip.inner
            })
            .inner;
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        arrow(ui, cx, source, pick);
        picked_in_chip(ui, cx, source, pick, path, false)
    })
    .inner
}

/// The arrow that opens the page of the pick, where it has one.
fn arrow(ui: &mut Ui, cx: &mut FormCx, source: &dyn PickSource, pick: &PickedKey) {
    if pick.is_empty() {
        return;
    }
    let name = source.named(cx, pick);
    let Some(opens) = source.opens(pick) else {
        return;
    };
    let said = format!("Open {name}");
    let arrow = glyph::button(ui, Mark::Arrow, ARROW, theme::MUTED, &said);
    cx.leads(&arrow, || opens);
}

const ARROW: f32 = 22.0;

/// The chip a value is picked in, with its popover, `fitted` to what it names or as wide as the
/// room: whether another was picked.
fn picked_in_chip(
    ui: &mut Ui,
    cx: &mut FormCx,
    source: &dyn PickSource,
    pick: &mut PickedKey,
    path: &str,
    fitted: bool,
) -> bool {
    let id = ui.id().with(path).with("picker");
    let mut changed = false;
    {
        // Of its own name, as what stands before it comes and goes with the pick, which would take
        // the keyboard from it.
        let own = egui::UiBuilder::new().id(id.with("chip"));
        let response = ui.scope_builder(own, |ui| chip(ui, cx, source, pick, path, fitted));
        let response = response.inner;
        if let Some(dragged) = response.dnd_hover_payload::<Dragged>() {
            let verdict = source.accepts(cx, &dragged);
            let (ink, text) = match &verdict {
                Ok(dropped) => (
                    theme::ACCENT,
                    format!("drop to pick {}", source.named(cx, dropped)),
                ),
                Err(reason) => (theme::DANGER, reason.clone()),
            };
            ui.painter().rect_stroke(
                response.rect,
                4.0,
                Stroke::new(2.0, ink),
                egui::StrokeKind::Outside,
            );
            if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                let painter = ui
                    .ctx()
                    .layer_painter(egui::LayerId::new(egui::Order::Tooltip, id.with("verdict")));
                chip::floating(
                    &painter,
                    pointer + egui::vec2(12.0, 34.0),
                    egui::Align2::LEFT_TOP,
                    &text,
                    theme::RAISED,
                    ink,
                    12.0,
                );
            }
        }
        if let Some(dragged) = drag::dropped::<Dragged>(&response) {
            match source.accepts(cx, &dragged) {
                Ok(dropped) => {
                    if dropped != *pick {
                        *pick = dropped;
                        changed = true;
                    }
                }
                Err(reason) => cx.state.status = vec![reason],
            }
        }
        if std::mem::take(&mut cx.autofocus) {
            egui::Popup::open_id(ui.ctx(), id);
        }
        let popup = egui::Popup::from_toggle_button_response(&response)
            .id(id)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(WIDTH);
        let shown = popup.show_steady(|ui| choose(ui, cx, source, pick, path, id));
        let Some(chosen) = shown.map(|shown| shown.inner) else {
            return changed;
        };
        match chosen {
            Some(Chosen::Pick(chosen)) if chosen != *pick => {
                *pick = chosen;
                changed = true;
            }
            Some(Chosen::New(action)) => cx.actions.push(action),
            _ => {}
        }
        if !egui::Popup::is_id_open(ui.ctx(), id) {
            response.request_focus();
        }
    }
    changed
}

/// The chip a pick is shown on: its picture and what it is called, or what holding nothing means.
fn chip(
    ui: &mut Ui,
    cx: &mut FormCx,
    source: &dyn PickSource,
    pick: &PickedKey,
    path: &str,
    fitted: bool,
) -> egui::Response {
    let name = if pick.is_empty() {
        {
            let said = cx.said_while_empty().filter(|said| !said.is_empty());
            said.unwrap_or_else(|| source.invites())
        }
    } else {
        source.named(cx, pick)
    };
    let response = controls::pressable(ui, |ui| {
        input::frame().show(ui, |ui| {
            let mut named = |ui: &mut Ui| {
                let words = if pick.is_empty() {
                    theme::muted(&name)
                } else {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(PICTURE), Sense::hover());
                    let mut unlimited = u32::MAX;
                    face(ui, cx, source, pick, rect, &mut unlimited);
                    face::body(&name)
                };
                ui.add(egui::Label::new(words).truncate().selectable(false));
            };
            let caret = Mark::CaretDown.text(11.0).color(theme::MUTED);
            if fitted {
                ui.horizontal(|ui| {
                    ui.set_height(input::ROW_HEIGHT);
                    let room = (ui.available_width() - CARET).max(0.0);
                    ui.scope(|ui| {
                        ui.set_max_width(room);
                        named(ui);
                    });
                    ui.label(caret);
                });
                return;
            }
            let row = egui::vec2(ui.available_width(), input::ROW_HEIGHT);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                ui.label(caret);
                ui.with_layout(Layout::left_to_right(Align::Center), named);
            });
        })
    })
    .response;
    let field = path.rsplit('/').next().unwrap_or(path);
    response.widget_info(|| {
        let said = format!("{}: {name}", schema::title(field));
        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), said)
    });
    if response.has_focus() {
        controls::focus_ring(ui.painter(), response.rect, controls::RADIUS);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// How wide the chip of a thing is that has its `name` whole, with the arrow that `opens` it where
/// it has one, `gap` between its parts.
pub(crate) fn thing_width(ui: &Ui, name: &str, opens: bool, gap: f32) -> f32 {
    let arrow = if opens { gap + ARROW } else { 0.0 };
    blank_width(ui, name, gap) + PICTURE + gap + arrow
}

/// How wide the chip is that holds nothing and has the `words` for that whole, `gap` between its
/// parts.
pub(crate) fn blank_width(ui: &Ui, words: &str, gap: f32) -> f32 {
    let words = egui::WidgetText::from(face::body(words)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let frame = input::frame().total_margin().sum().x;
    words.size().x + gap + CARET + frame
}

const PICTURE: f32 = 18.0;
/// The room the caret of a chip takes after what it names.
const CARET: f32 = 18.0;

/// What was chosen in an open list.
pub(crate) enum Chosen {
    Pick(PickedKey),
    /// Something new, which the action makes and links.
    New(FormAction),
}

impl Chosen {
    /// The same, a new row going into the list `home`.
    fn kept_in(self, home: Option<ListHome>) -> Chosen {
        match self {
            Chosen::New(FormAction::NewRow {
                table, path, name, ..
            }) => Chosen::New(FormAction::NewRow {
                table,
                path,
                name,
                home,
            }),
            chosen => chosen,
        }
    }
}

/// The list the picker `id` opens for the value at `path`, `held` marked in it: what was chosen.
/// The keys it takes are its own while it is open.
pub(crate) fn choose(
    ui: &mut Ui,
    cx: &mut FormCx,
    source: &dyn PickSource,
    held: &PickedKey,
    path: &str,
    id: egui::Id,
) -> Option<Chosen> {
    if menu::opened_afresh(ui, id) {
        forget(ui, id);
    }
    if homes::asked(ui, id) {
        let offers = found(ui, cx, source, id).homes;
        homes::choose(ui, cx.project, &offers, path, id);
        return None;
    }
    let search_id = id.with("search");
    let mut typed = draft_of(ui, search_id).unwrap_or_default();
    let hint = format!("Filter {}", words::several(&source.one()));
    let search = menu::search_box(ui, &mut typed, &hint);
    input::default_focus(ui, &search);
    if search.changed() {
        set_draft(ui, search_id, &typed);
        light(ui, id, None);
    }
    let typed = typed.trim().to_owned();
    let category = categories(ui, source, id);
    let found = found(ui, cx, source, id);
    let new = source.news(cx, &typed);
    let home = homes::picked(ui, &found.homes, id);
    let list = Listed::of(
        cx,
        source,
        &found,
        (&typed, category.as_deref()),
        new.is_some(),
    );
    let choices = list.choices();
    let begins = list.begins(held, &typed);
    let mut lit = lit(ui, id).or(begins);
    let (up, down, enter, escape) = ui.input(|i| {
        let arrow = EditorKey::Move.arrow(i);
        (
            arrow == Some([0, -1]),
            arrow == Some([0, 1]),
            EditorKey::Confirm.pressed(i),
            EditorKey::Cancel.pressed(i),
        )
    });
    if up || down {
        let at = lit.and_then(|lit| choices.iter().position(|line| *line == lit));
        let to = match at {
            Some(at) if down => (at + 1).min(choices.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        lit = choices.get(to).copied();
        light(ui, id, lit);
    }
    let mut drawing = Drawing {
        source,
        apart: &found.apart,
        held,
        lit,
        home: home.as_ref(),
        budget: icons::DECODES_PER_FRAME,
        pressed: None,
        asks_home: false,
        told: Vec::new(),
    };
    ui.add_space(2.0);
    let area = menu::list(LIST_HEIGHT).across().id_salt(id.with("list"));
    // What makes a new thing stands over the list, in sight wherever the list is scrolled to.
    let over = usize::from(matches!(list.lines.first(), Some(Line::New)));
    let label = new.as_ref().map(|new| new.label.as_str());
    let label = label.unwrap_or_default();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in 0..over {
            drawing.line(ui, cx, (index, &list.lines[index]), label);
        }
        area.show_rows(ui, LINE, list.lines.len() - over, |ui, shown| {
            let top = ui.cursor().top();
            for index in shown.clone() {
                let index = index + over;
                drawing.line(ui, cx, (index, &list.lines[index]), label);
            }
            let brought = lit.filter(|_| up || down || menu::opened_afresh(ui, id.with("lit")));
            if let Some(lit) = brought.and_then(|lit| lit.checked_sub(over)) {
                let y = top + (lit as f32 - shown.start as f32) * LINE;
                let line = Rect::from_x_y_ranges(ui.max_rect().x_range(), y..=y + LINE);
                ui.scroll_to_rect(line, None);
            }
        });
    });
    let Drawing {
        pressed,
        told,
        asks_home,
        ..
    } = drawing;
    if asks_home {
        homes::ask(ui, id);
        return None;
    }
    tell(
        ui,
        (&list, &found.apart),
        (path, &typed),
        search.rect,
        told,
        lit,
        new.as_ref(),
    );
    let chosen = pressed.or(lit.filter(|_| enter));
    let chosen = chosen.and_then(|line| match &list.lines[line] {
        Line::New => {
            let gives = new.and_then(|new| new.gives);
            gives.map(|gives| gives.kept_in(home.map(|offer| offer.home)))
        }
        Line::Thing(candidate, _) => Some(Chosen::Pick(candidate.pick.clone())),
        _ => None,
    });
    if let Some(Chosen::Pick(pick)) = &chosen {
        cx.state.last_used.used(source.kind(), &pick.key);
    }
    if chosen.is_some() || escape {
        forget(ui, id);
        ui.close();
    }
    chosen
}

const LIST_HEIGHT: f32 = 360.0;
const LINE: f32 = 28.0;
const FACE: f32 = 18.0;
pub(crate) const WIDTH: f32 = 340.0;

/// A line of the open list.
enum Line {
    /// Makes a new thing.
    New,
    Heading {
        title: String,
        count: Option<usize>,
    },
    /// A thing, under the heading at the place given.
    Thing(PickerCandidate, usize),
    /// What the list says in the place of things.
    Said(String),
}

/// The lines of an open list as what was typed narrows them, all as tall as one another.
struct Listed {
    lines: Vec<Line>,
}

impl Listed {
    fn of(
        cx: &FormCx,
        source: &dyn PickSource,
        found: &Found,
        (typed, category): (&str, Option<&str>),
        makes_new: bool,
    ) -> Listed {
        let among: Vec<_> = (found.candidates.iter())
            .filter(|candidate| category.is_none_or(|category| candidate.pick.category == category))
            .collect();
        let fits = Sought::of(typed).best_first(among.iter().map(|fit| fit.name.as_str()));
        let fits: Vec<_> = fits.into_iter().map(|place| among[place]).collect();
        let mut listed = Listed { lines: Vec::new() };
        if makes_new {
            listed.lines.push(Line::New);
        }
        if fits.is_empty() {
            listed.lines.push(Line::Said(match typed {
                "" => format!("No {} to choose from yet.", words::several(&source.one())),
                typed => format!("Nothing here is called '{typed}'."),
            }));
            return listed;
        }
        if typed.is_empty() && !found.in_lists {
            let used = cx.state.last_used.of(source.kind()).iter();
            let used = used.filter_map(|key| fits.iter().find(|fit| fit.pick.key == *key));
            listed.group(RECENT, None, used.copied().collect());
        }
        let mut groups: Vec<_> = found.groups.iter().collect();
        if !typed.is_empty() {
            groups.sort_by_key(|(folder, _)| {
                let nearest = fits.iter().position(|fit| fit.folder == *folder);
                nearest.unwrap_or(usize::MAX)
            });
        }
        for (folder, title) in groups {
            let held: Vec<_> = fits
                .iter()
                .filter(|fit| fit.folder == *folder)
                .copied()
                .collect();
            listed.group(title, Some(held.len()), held);
        }
        listed
    }

    fn group(&mut self, title: &str, count: Option<usize>, held: Vec<&PickerCandidate>) {
        if held.is_empty() {
            return;
        }
        let heading = self.lines.len();
        self.lines.push(Line::Heading {
            title: title.to_owned(),
            count,
        });
        let held = held.into_iter().cloned();
        self.lines
            .extend(held.map(|candidate| Line::Thing(candidate, heading)));
    }

    /// The places of the lines that can be chosen.
    fn choices(&self) -> Vec<usize> {
        let chosen = |line: &Line| matches!(line, Line::New | Line::Thing(..));
        let lines = self.lines.iter().enumerate();
        lines
            .filter(|(_, line)| chosen(line))
            .map(|(at, _)| at)
            .collect()
    }

    /// The line lit before the keys move: what the field holds, the first thing, or what makes a new
    /// one where a name is typed that nothing has.
    fn begins(&self, held: &PickedKey, typed: &str) -> Option<usize> {
        let is_held = |line: &Line| matches!(line, Line::Thing(one, _) if one.pick == *held);
        let is_thing = |line: &Line| matches!(line, Line::Thing(..));
        let mut lines = self.lines.iter();
        let first = self.lines.iter().position(is_thing);
        let new = matches!(self.lines.first(), Some(Line::New)).then_some(0);
        (typed.is_empty().then(|| lines.position(is_held)).flatten())
            .or(first)
            .or(new)
    }
}

const RECENT: &str = "Recent";

/// What the lines of an open list are drawn with, and which was pressed.
struct Drawing<'a> {
    source: &'a dyn PickSource,
    apart: &'a HashMap<PickedKey, String>,
    held: &'a PickedKey,
    lit: Option<usize>,
    /// The list a new one goes into, where it goes into one.
    home: Option<&'a HomeOffer>,
    budget: u32,
    pressed: Option<usize>,
    /// Whether another list for the new one is asked for.
    asks_home: bool,
    /// Where each line in sight stands, for a probe.
    told: Vec<(usize, Rect)>,
}

impl Drawing<'_> {
    fn line(&mut self, ui: &mut Ui, cx: &mut FormCx, (index, line): (usize, &Line), new: &str) {
        let size = Vec2::new(ui.available_width(), LINE);
        let sense = match line {
            Line::New | Line::Thing(..) => Sense::CLICK,
            Line::Heading { .. } | Line::Said(_) => Sense::hover(),
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        self.told.push((index, rect.intersect(ui.clip_rect())));
        let within = rect.shrink2(Vec2::new(8.0, 0.0));
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(within)
                .layout(Layout::left_to_right(Align::Center)),
        );
        inside.spacing_mut().item_spacing.x = 8.0;
        match line {
            Line::Heading { title, count } => {
                let said = match count {
                    Some(count) if *count > 1 => {
                        format!("{title} · {}", words::thousands(*count))
                    }
                    _ => title.clone(),
                };
                let heading = TextRole::Band.widget_text(&said, ink::RUBRIC);
                inside.add(egui::Label::new(heading).truncate().selectable(false));
            }
            Line::Said(said) => {
                let said = face::small_faint(said);
                inside.add(egui::Label::new(said).truncate().selectable(false));
            }
            Line::New => {
                self.ground(ui, index, rect, &response, new);
                let (mark, _) = inside.allocate_exact_size(Vec2::splat(FACE), Sense::hover());
                Mark::Plus.paint(ui.painter(), mark.shrink(2.0), ink::INK2);
                let Some(home) = self.home else {
                    let new = egui::Label::new(face::body(new)).truncate();
                    inside.add(new.selectable(false));
                    return;
                };
                let into = words::clip(&home.title, homes::LONGEST);
                let room = controls::dropdown_width(&inside, &into) + 8.0;
                inside.scope(|ui| {
                    ui.set_max_width((ui.available_width() - room).max(0.0));
                    let new = egui::Label::new(face::body(format!("{new} in"))).truncate();
                    ui.add(new.selectable(false));
                });
                self.asks_home = controls::dropdown(&mut inside, into).clicked();
            }
            Line::Thing(candidate, _) => {
                self.ground(ui, index, rect, &response, &candidate.name);
                self.thing(&mut inside, cx, candidate);
            }
        }
    }

    /// What a line that can be pressed stands on, and what pressing it does.
    fn ground(&mut self, ui: &Ui, index: usize, rect: Rect, response: &egui::Response, name: &str) {
        let lit = self.lit == Some(index);
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, lit, name));
        let wash = match (lit, response.hovered()) {
            (true, _) => theme::ACCENT_SOFT,
            (false, true) => ink::gold_wash(0.2),
            (false, false) => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, 3.0, wash);
        if response.clicked() {
            self.pressed = Some(index);
        }
    }

    fn thing(&mut self, ui: &mut Ui, cx: &mut FormCx, candidate: &PickerCandidate) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(FACE), Sense::hover());
        face(ui, cx, self.source, &candidate.pick, rect, &mut self.budget);
        let name = face::body(&candidate.name);
        let name = if candidate.pick == *self.held {
            face::bold(&candidate.name)
        } else {
            name
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(note) = &candidate.note {
                ui.add(egui::Label::new(face::small_faint(note)).selectable(false));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate().selectable(false));
                if let Some(apart) = self.apart.get(&candidate.pick) {
                    let apart = face::small_faint(apart);
                    ui.add(egui::Label::new(apart).truncate().selectable(false));
                }
            });
        });
    }
}

/// The chips of the kinds listed together, where there are several: the one picked.
fn categories(ui: &mut Ui, source: &dyn PickSource, id: egui::Id) -> Option<String> {
    let category_id = id.with("category");
    let mut picked = draft_of(ui, category_id);
    let categories = source.categories();
    if categories.is_empty() {
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for listed in &categories {
            let on = picked.as_deref() == Some(listed.id.as_str());
            if chip::toggle(ui, &listed.label, on).clicked() {
                picked = (!on).then(|| listed.id.clone());
                match &picked {
                    Some(picked) => set_draft(ui, category_id, picked),
                    None => clear_draft(ui, category_id),
                }
                light(ui, id, None);
            }
        }
    });
    picked
}

/// Tells a probe what the open list shows.
fn tell(
    ui: &Ui,
    (list, apart): (&Listed, &HashMap<PickedKey, String>),
    (path, typed): (&str, &str),
    search: Rect,
    drawn: Vec<(usize, Rect)>,
    lit: Option<usize>,
    new: Option<&PickerNew>,
) {
    if !shown::probed(ui.ctx()) {
        return;
    }
    let mut picker = ShownPicker {
        pointer: plain_pointer(path),
        rect: ui.min_rect(),
        search,
        typed: typed.to_owned(),
        new: None,
        groups: Vec::new(),
        rows: Vec::new(),
    };
    for (index, line) in list.lines.iter().enumerate() {
        if let Line::Heading { title, .. } = line {
            let under = |line: &&Line| matches!(line, Line::Thing(_, heading) if *heading == index);
            let held = list.lines.iter().filter(under).count();
            picker.groups.push((title.clone(), held));
        }
    }
    for (index, rect) in drawn.into_iter().filter(|(_, rect)| rect.is_positive()) {
        let row = |name: &str| ShownPickerRow {
            group: None,
            name: name.to_owned(),
            apart: None,
            file: None,
            lit: lit == Some(index),
            rect,
        };
        match (&list.lines[index], new) {
            (Line::New, Some(new)) => picker.new = Some(row(&new.label)),
            (Line::Thing(one, heading), _) => picker.rows.push(ShownPickerRow {
                group: match &list.lines[*heading] {
                    Line::Heading { title, .. } => Some(title.clone()),
                    _ => None,
                },
                apart: apart.get(&one.pick).cloned(),
                file: Some(one.pick.key.clone()),
                ..row(&one.name)
            }),
            _ => {}
        }
    }
    shown::picker(ui.ctx(), picker);
}

/// What stands for a pick: its picture, or its kind's icon.
fn face(
    ui: &Ui,
    cx: &mut FormCx,
    source: &dyn PickSource,
    pick: &PickedKey,
    rect: Rect,
    budget: &mut u32,
) {
    let picture = icons::picture(
        ui.ctx(),
        &mut cx.state.thumbnails,
        cx.project,
        &pick.key,
        budget,
    );
    let icon = source.icon(pick);
    icons::paint_file(ui.painter(), rect, picture, icon, IconTone::Normal);
}

/// What an open popover lists, found again only once the files or what they load into change:
/// finding it reads every file of the kinds it lists.
#[derive(Clone)]
struct Found {
    from: (u64, u64),
    candidates: Arc<[PickerCandidate]>,
    /// The folders they lie in, each with what its group is called, in order.
    groups: Arc<[(String, String)]>,
    /// What tells each of those that share their name from the others.
    apart: Arc<HashMap<PickedKey, String>>,
    /// Whether the groups are lists a designer made, which stand in an order of their own.
    in_lists: bool,
    homes: Arc<[HomeOffer]>,
}

fn found(ui: &Ui, cx: &FormCx, source: &dyn PickSource, id: egui::Id) -> Found {
    let key = id.with("found");
    let from = (cx.project.files.revision(), cx.project.generation);
    let known = ui.data(|data| data.get_temp::<Found>(key));
    if let Some(found) = known.filter(|found| found.from == from) {
        return found;
    }
    let lists = source.lists(cx);
    if let Some(lists) = lists {
        let found = Found {
            from,
            candidates: lists.candidates.into(),
            groups: lists.groups.into(),
            apart: Arc::default(),
            in_lists: true,
            homes: lists.homes.into(),
        };
        ui.data_mut(|data| data.insert_temp(key, found.clone()));
        return found;
    }
    let mut candidates = source.candidates(cx);
    candidates.sort_by_cached_key(|one| {
        let after = !source.comes_first(&one.pick);
        (after, one.name.to_lowercase(), one.pick.key.clone())
    });
    let named: Vec<(&str, &str)> = (candidates.iter())
        .map(|one| (one.pick.key.as_str(), one.name.as_str()))
        .collect();
    let told = names::told_apart(&cx.files.index(), &named);
    let apart = candidates.iter().zip(told);
    let apart: HashMap<PickedKey, String> = apart
        .filter_map(|(one, told)| Some((one.pick.clone(), told?)))
        .collect();
    let groups = groups_of(cx, source, &candidates);
    let found = Found {
        from,
        apart: apart.into(),
        groups: groups.into(),
        candidates: candidates.into(),
        in_lists: false,
        homes: Arc::default(),
    };
    ui.data_mut(|data| data.insert_temp(key, found.clone()));
    found
}

/// The groups `candidates` stand in as their lists name them, that of what comes first at the top
/// and what every game starts with last.
fn groups_of(
    cx: &FormCx,
    source: &dyn PickSource,
    candidates: &[PickerCandidate],
) -> Vec<(String, String)> {
    let index = cx.files.index();
    let mut groups: BTreeMap<&str, &PickedKey> = BTreeMap::new();
    for one in candidates {
        groups.entry(&one.folder).or_insert(&one.pick);
    }
    let mut titles: HashMap<&str, HashMap<String, String>> = HashMap::new();
    let mut groups: Vec<(String, String)> = groups
        .into_iter()
        .map(|(folder, within)| {
            let title = match lists::list_of(&index, &within.key) {
                Some(list) if folder.is_empty() => lists::group_name(&index, list, folder),
                Some(list) => {
                    let titles = titles
                        .entry(list.title)
                        .or_insert_with(|| lists::group_names(&index, list));
                    titles.get(folder).cloned().unwrap_or_default()
                }
                None if rules::lists(&within.category) => rules::title(&within.category),
                None => folder.to_owned(),
            };
            (folder.to_owned(), title)
        })
        .collect();
    let leads = candidates.iter().find(|one| source.comes_first(&one.pick));
    let leads = leads.map(|one| one.folder.as_str());
    groups.sort_by_cached_key(|(folder, title)| {
        let after = leads != Some(folder.as_str());
        (after, folder == STARTER_DIR, title.to_lowercase())
    });
    groups
}

/// The line the keys moved to.
fn lit(ui: &Ui, id: egui::Id) -> Option<usize> {
    ui.data(|data| data.get_temp(id.with("lit line")))
}

fn light(ui: &Ui, id: egui::Id, line: Option<usize>) {
    let id = id.with("lit line");
    ui.data_mut(|data| match line {
        Some(line) => {
            data.insert_temp(id, line);
        }
        None => {
            data.remove_temp::<usize>(id);
        }
    });
}

fn forget(ui: &Ui, id: egui::Id) {
    ui.data_mut(|data| data.remove::<Found>(id.with("found")));
    clear_draft(ui, id.with("search"));
    clear_draft(ui, id.with("category"));
    homes::forget(ui, id);
    light(ui, id, None);
}

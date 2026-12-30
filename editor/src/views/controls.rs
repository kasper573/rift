//! The controls page: every thing a player does, with the keys and buttons it goes by.

use std::collections::BTreeMap;

use bevy::input::keyboard::KeyCode;
use bevy::input::mouse::MouseButton;
use engine::core::content::Content;
use engine::field;
use engine::systems::GameSettings;
use engine::systems::input::InputMessages;
use engine::systems::input::map::{
    Clicks, Controls, InputAction, InputBinding, InputBindingKind, KeyModifiers, WheelTurn,
};
use engine::systems::messages;
use serde::Deserialize;
use serde::de::value::{Error as NameError, StrDeserializer};
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::egui::{self, Key, Rect, Sense, Ui, Vec2};
use ui::field::{Beside, FieldRoom, FieldShown};
use ui::{chip, controls, face, field, glyph, theme};

use crate::app::Editor;
use crate::forms::{self, FieldOf, FormChange, FormCx, Standing};
use crate::row_form::settings;
use crate::schema;

#[derive(Default)]
pub struct ControlsView {
    /// The action whose keys are open under its row.
    pub open: Option<InputAction>,
    /// The next key or button pressed is bound to it, while that is waited for.
    pub taking: Option<Taking>,
    /// What was waited for until the press that is still held, whose release doesn't ask anew.
    left: Option<Taking>,
}

/// What the next key or button pressed is taken as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taking {
    /// One key more.
    More,
    /// Another in the place of the one there.
    InPlaceOf(usize),
}

const NAMES: f32 = 270.0;
/// The least room for what stands beside the keys of an action.
const BESIDE_KEYS: f32 = 90.0;
const ROW: f32 = 30.0;

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui) {
    let content = editor.loaded();
    let mut view = std::mem::take(&mut editor.views.controls);
    settings::page(editor, ui, "The controls", |ui, cx, value| {
        table(ui, cx, content.as_ref(), &mut view, value)
    });
    editor.views.controls = view;
}

/// What the player calls `action`.
fn called(content: Option<&Content>, action: InputAction) -> String {
    match content {
        Some(content) => messages::of(content).controls.of(action).to_owned(),
        None => schema::title(action.into()),
    }
}

/// How the player reads `bindings`: *Space, Enter*.
fn read(words: Option<&InputMessages>, bindings: &[InputBinding]) -> String {
    let Some(words) = words else {
        return String::new();
    };
    let names: Vec<String> = bindings.iter().map(|binding| binding.name(words)).collect();
    names.join(", ")
}

fn table(
    ui: &mut Ui,
    cx: &mut FormCx,
    content: Option<&Content>,
    view: &mut ControlsView,
    value: &mut Value,
) -> FormChange {
    let path = field!(GameSettings, controls);
    let key = &path[1..];
    let reader = cx.project.reader();
    let held = value.get(key).cloned().unwrap_or(Value::Object(Map::new()));
    let bound: Controls = match reader.from_json(&held) {
        Ok(bound) => bound,
        Err(why) => {
            field::refusal(ui, &why);
            return FormChange::default();
        }
    };
    let mut held = match held {
        Value::Object(held) => held,
        _ => Map::new(),
    };
    let words = content.map(|content| &messages::of(content).input);
    let mut goes_by: BTreeMap<String, Vec<InputAction>> = BTreeMap::new();
    for (action, bindings) in bound.iter() {
        for binding in bindings {
            goes_by
                .entry(format!("{binding:?}"))
                .or_default()
                .push(action);
        }
    }
    let shared = |action: InputAction, binding: &InputBinding| -> Vec<String> {
        let all = goes_by.get(&format!("{binding:?}"));
        let others = all.into_iter().flatten().filter(|other| **other != action);
        others.map(|other| called(content, *other)).collect()
    };
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        for (heading, width) in [("Action", NAMES), ("Keys", 0.0)] {
            let size = Vec2::new(width.max(60.0), ROW);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_min_width(size.x);
                ui.label(theme::strong(heading));
            });
        }
    });
    form_rule(ui);
    let mut changed = FormChange::default();
    for &action in InputAction::VARIANTS {
        let bindings = bound.bindings(action);
        let name = called(content, action);
        let mut same: Vec<String> = Vec::new();
        for binding in bindings {
            let others = shared(action, binding);
            same.extend(
                others
                    .into_iter()
                    .filter(|other| !same.contains(other))
                    .collect::<Vec<_>>(),
            );
        }
        let said = match (bindings, same.as_slice()) {
            ([], _) => "Needs a key".to_owned(),
            (bindings, []) => read(words, bindings),
            (bindings, same) => format!("{}, as {}", read(words, bindings), same.join(" and ")),
        };
        let open = view.open == Some(action);
        let wrong = bindings.is_empty() || !same.is_empty();
        let pointer = action.pointer();
        let row = line(ui, &name, &said, open, wrong);
        cx.drawn(ui, &pointer, row.rect);
        if row.clicked() {
            view.open = (!open).then_some(action);
            view.taking = None;
        }
        if view.open == Some(action) {
            let opened = Opened {
                action,
                name: &name,
                bindings,
                words,
                shared: &shared,
            };
            let place = Rect::from_min_max(
                egui::pos2(row.rect.left() + NAMES + 14.0, row.rect.top()),
                egui::pos2(row.rect.right(), f32::INFINITY),
            );
            let layout = egui::Layout::top_down(egui::Align::Min);
            let within = egui::UiBuilder::new().max_rect(place).layout(layout);
            let shown = ui.scope_builder(within, |ui| {
                ui.spacing_mut().interact_size.y = ROW;
                changed |= opened.show(ui, cx, view, &mut held);
            });
            ui.advance_cursor_after_rect(row.rect.union(shown.response.rect));
        }
    }
    if changed.is_some() {
        value[key] = Value::Object(held);
    }
    changed
}

fn form_rule(ui: &mut Ui) {
    let at = ui.cursor().min;
    let across = at.x..=at.x + ui.available_width();
    ui.painter()
        .hline(across, at.y, egui::Stroke::new(1.0, theme::BORDER));
    ui.add_space(2.0);
}

/// A row of the table: what the player does, and what `said` says it goes by.
fn line(ui: &mut Ui, name: &str, said: &str, open: bool, wrong: bool) -> egui::Response {
    let size = Vec2::new(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            true,
            open,
            format!("{name}: {said}"),
        )
    });
    let painter = ui.painter_at(rect);
    let marks = controls::RowMarked {
        hovered: response.hovered(),
        selected: open,
        focused: response.has_focus(),
    };
    painter.add(controls::row_marks(rect, marks));
    let keys = Rect::from_min_max(rect.min + Vec2::new(NAMES + 8.0, 0.0), rect.max);
    if wrong {
        painter.rect_filled(keys, 0.0, ui::ink::wash(theme::BLOCKED, 0.16));
    }
    let named = Rect::from_min_size(rect.min + Vec2::new(8.0, 0.0), Vec2::new(NAMES, ROW));
    for (within, text, color) in [
        (named, name, theme::TEXT),
        (
            keys,
            if open { "" } else { said },
            if wrong { theme::BLOCKED } else { theme::TEXT },
        ),
    ] {
        let words = egui::WidgetText::from(egui::RichText::new(text).color(color));
        let label = egui::Label::new(words).truncate().selectable(false);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let place = within.shrink2(Vec2::new(6.0, 0.0));
        ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout))
            .add(label);
    }
    response
}

/// The keys of one action, each taken off by its cross, and the next one taken as it is pressed.
struct Opened<'a> {
    action: InputAction,
    name: &'a str,
    bindings: &'a [InputBinding],
    words: Option<&'a InputMessages>,
    shared: &'a dyn Fn(InputAction, &InputBinding) -> Vec<String>,
}

impl Opened<'_> {
    fn show(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        view: &mut ControlsView,
        held: &mut Map<String, Value>,
    ) -> FormChange {
        let word: &'static str = self.action.into();
        let pointer = self.action.pointer();
        let list_of = schema::property(cx.root, &field!(GameSettings, controls)[1..]);
        let field = FieldOf {
            name: word,
            schema: schema::property(schema::resolve(cx.root, list_of), word),
            required: true,
        };
        let mut stands = forms::standing(cx, field, held.get(word), &pointer);
        if let (Standing::Changed { back }, Some(said)) = (&mut stands, self.beneath(cx)) {
            *back = said;
        }
        let refused = forms::refused_at(cx, &stands, &pointer);
        let mut changed = FormChange::default();
        let mut bindings = self.bindings.to_vec();
        let mut beside = Beside::default();
        let row = ui.horizontal_wrapped(|ui| {
            if self.keys(ui, view, &mut bindings) {
                let mut bound = Controls::default();
                bound.bind(self.action, bindings);
                if let Ok(json) = cx.project.reader().to_json(&bound) {
                    let keys = json.get(word).cloned().unwrap_or_default();
                    held.insert(word.to_owned(), keys);
                    changed = FormChange::at(&pointer);
                }
            }
            // What is left of the line, or a line of its own where the keys leave too little.
            let left = ui.available_size_before_wrap().x;
            let room = if left < BESIDE_KEYS {
                ui.available_width()
            } else {
                left
            };
            beside = field::beside_of(ui, self.name, stands.state(), FieldRoom::Page, room);
        });
        if let Some(refused) = &refused {
            field::refusal(ui, refused);
        }
        let shown = FieldShown {
            rect: row.response.rect,
            boxed: row.response.rect,
            beside,
        };
        let said = forms::shown_value(ui, cx, field, &stands, held);
        forms::report(ui, cx, (self.name, &stands, &pointer), said, &shown);
        changed |= forms::settled(cx, word, held, &pointer, beside.act);
        changed
    }

    /// The keys the action goes by where the game says none of its own, and whose they are.
    fn beneath(&self, cx: &FormCx) -> Option<String> {
        let laid = cx.laid.as_ref()?;
        let (beneath, whose) = laid.beneath(&self.action.pointer())?;
        let word: &'static str = self.action.into();
        let one = Value::Object(Map::from_iter([(word.to_owned(), beneath.clone())]));
        let was: Controls = cx.project.reader().from_json(&one).ok()?;
        let was = read(self.words, was.bindings(self.action));
        Some(format!("{was}, from {whose}"))
    }

    /// Whether anything was bound or taken off.
    fn keys(&self, ui: &mut Ui, view: &mut ControlsView, bindings: &mut Vec<InputBinding>) -> bool {
        if !ui.input(|input| input.pointer.any_down() || input.pointer.any_released()) {
            view.left = None;
        }
        let mut changed = false;
        let mut remove = None;
        let mut again = None;
        let last = bindings.len() == 1;
        for (index, binding) in bindings.iter_mut().enumerate() {
            let others = (self.shared)(self.action, binding);
            let edge = if others.is_empty() {
                theme::BORDER
            } else {
                theme::BLOCKED
            };
            let shown = chip::holding(ui, theme::RAISED, edge, |ui| {
                if let Some(words) = self.words {
                    let cap = ui.scope(|ui| controls::key_hint(ui, &binding.cap(words)));
                    let name = format!("Press another in the place of {}", binding.name(words));
                    let cap = cap.response.interact(Sense::click());
                    cap.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                    });
                    if cap
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        again = Some(Taking::InPlaceOf(index));
                    }
                }
                if let InputBinding::Click(click) = binding {
                    changed |= times(ui, index, &mut click.times);
                }
                let off = "The last one can't go: every action needs a key";
                if last {
                    let mark = glyph::show(ui, glyph::Mark::Lock, 12.0, theme::FAINT);
                    mark.on_hover_text(off);
                } else if controls::remove(ui, "Take the key off").clicked() {
                    remove = Some(index);
                }
            });
            if !others.is_empty() {
                shown
                    .response
                    .on_hover_text(format!("As {}", others.join(" and ")));
            }
        }
        if let Some(index) = remove {
            bindings.remove(index);
            view.taking = None;
            changed = true;
        }
        let reads: Vec<InputBindingKind> = self
            .action
            .readings()
            .iter()
            .flat_map(|gesture| gesture.bindings())
            .copied()
            .collect();
        let takes: Vec<String> = reads
            .iter()
            .map(|kind| schema::title((*kind).into()))
            .collect();
        let takes = takes.join(", ").to_lowercase();
        let mut here = None;
        if controls::marked(ui, glyph::Mark::Plus, "Key").clicked() {
            again = Some(Taking::More);
        }
        if view.taking.is_some() {
            here = Some(waits(ui, &reads));
        }
        ui.label(face::small_faint(format!("It takes: {takes}")));
        if let Some(asked) = again {
            let stops = [view.taking, view.left].contains(&Some(asked));
            view.taking = (!stops).then_some(asked);
            view.left = None;
            ui.ctx().request_repaint();
            return changed;
        }
        let (Some(taking), Some(here)) = (view.taking, here) else {
            return changed;
        };
        match ui.input_mut(|input| capture(input, &reads, here)) {
            Some(Capture::Bound(binding)) => {
                if !bindings.contains(&binding) {
                    match taking {
                        Taking::InPlaceOf(index) if index < bindings.len() => {
                            bindings[index] = binding;
                        }
                        _ => bindings.push(binding),
                    }
                    changed = true;
                }
                view.taking = None;
            }
            Some(Capture::Elsewhere) => view.left = view.taking.take(),
            None => {}
        }
        changed
    }
}

/// Says that a key is waited for, where a click of the left button is taken as one: anywhere else
/// it is the page's own.
fn waits(ui: &mut Ui, reads: &[InputBindingKind]) -> Rect {
    let presses = [
        InputBindingKind::Click,
        InputBindingKind::Drag,
        InputBindingKind::Mouse,
    ];
    let said = if reads.iter().any(|kind| presses.contains(kind)) {
        "Press a key, or click here…"
    } else {
        "Press a key…"
    };
    let shown = chip::holding(ui, theme::ACCENT_SOFT, theme::ACCENT, |ui| {
        ui.label(theme::strong(said));
    });
    shown.response.rect
}

/// How many clicks in a row it takes.
fn times(ui: &mut Ui, index: usize, times: &mut Clicks) -> bool {
    let before = *times;
    let said = |times: Clicks| match u8::from(times) {
        1 => "once",
        2 => "twice",
        _ => "three times",
    };
    controls::combo(("times", index))
        .selected_text(said(before))
        .width(76.0)
        .show_ui(ui, |ui| {
            for count in 1..=3 {
                if let Ok(count) = Clicks::try_from(count) {
                    ui.selectable_value(times, count, said(count));
                }
            }
        });
    *times != before
}

enum Capture {
    Bound(InputBinding),
    /// The left button, pressed where it isn't taken.
    Elsewhere,
}

/// The binding the input's first key, click or turn of the wheel makes, taken out of the input so
/// the page doesn't act on it as well. The left button makes one only `here`.
fn capture(
    input: &mut egui::InputState,
    reads: &[InputBindingKind],
    here: Rect,
) -> Option<Capture> {
    let reads = |kind: InputBindingKind| reads.contains(&kind);
    let left = input.events.iter().any(|event| {
        matches!(event, egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: true, ..
        } if !here.contains(*pos))
    });
    if left {
        return Some(Capture::Elsewhere);
    }
    let (index, capture) = input.events.iter().enumerate().find_map(|(index, event)| {
        let binding = match event {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } if reads(InputBindingKind::Key) => key_code(physical_key.unwrap_or(*key))
                .map(|code| InputBinding::key(code).with(held(modifiers))),
            egui::Event::PointerButton {
                button,
                pressed: true,
                modifiers,
                ..
            } => {
                let button = match button {
                    egui::PointerButton::Primary => MouseButton::Left,
                    egui::PointerButton::Secondary => MouseButton::Right,
                    egui::PointerButton::Middle => MouseButton::Middle,
                    egui::PointerButton::Extra1 => MouseButton::Back,
                    egui::PointerButton::Extra2 => MouseButton::Forward,
                };
                [
                    (InputBindingKind::Click, InputBinding::click(button)),
                    (InputBindingKind::Drag, InputBinding::drag(button)),
                    (InputBindingKind::Mouse, InputBinding::mouse(button)),
                ]
                .into_iter()
                .find_map(|(kind, binding)| reads(kind).then_some(binding))
                .map(|binding| binding.with(held(modifiers)))
            }
            egui::Event::MouseWheel {
                delta, modifiers, ..
            } if reads(InputBindingKind::Wheel) && delta.y != 0.0 => {
                let turn = if delta.y > 0.0 {
                    WheelTurn::Up
                } else {
                    WheelTurn::Down
                };
                Some(InputBinding::wheel(turn).with(held(modifiers)))
            }
            _ => None,
        };
        binding.map(|binding| (index, binding))
    })?;
    input.events.remove(index);
    if matches!(capture, InputBinding::Wheel(_)) {
        input.smooth_scroll_delta = egui::Vec2::ZERO;
    }
    Some(Capture::Bound(capture))
}

fn held(modifiers: &egui::Modifiers) -> KeyModifiers {
    KeyModifiers {
        ctrl: modifiers.ctrl || modifiers.command,
        shift: modifiers.shift,
        alt: modifiers.alt,
        super_key: false,
    }
}

/// egui and bevy name a few keys apart; content stores bevy's names.
fn key_code(key: Key) -> Option<KeyCode> {
    let name = match key {
        Key::ArrowDown => "ArrowDown".to_owned(),
        Key::ArrowLeft => "ArrowLeft".to_owned(),
        Key::ArrowRight => "ArrowRight".to_owned(),
        Key::ArrowUp => "ArrowUp".to_owned(),
        Key::Equals => "Equal".to_owned(),
        Key::Backtick => "Backquote".to_owned(),
        Key::OpenBracket => "BracketLeft".to_owned(),
        Key::CloseBracket => "BracketRight".to_owned(),
        _ => {
            let name = key.name();
            match name.chars().next() {
                Some(first) if name.len() == 1 && first.is_ascii_alphabetic() => {
                    format!("Key{name}")
                }
                Some(first) if name.len() == 1 && first.is_ascii_digit() => format!("Digit{name}"),
                _ => name.to_owned(),
            }
        }
    };
    KeyCode::deserialize(StrDeserializer::<NameError>::new(&name)).ok()
}

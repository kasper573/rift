//! A field of a form: its label, the box its value is set in, where the value comes from with the
//! mark that takes it off or brings the inherited one back, and what it is for. Everything but the
//! box takes room that is kept in every state, so nothing moves when the state changes.

use egui::{
    Align, Label, Layout, Rect, Response, Sense, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};

use crate::controls::{self, CONTROL_HEIGHT, Pill};
use crate::face;
use crate::glyph::{self, Mark};
use crate::{ink, theme};

/// Where a field's value stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldState<'a> {
    /// Set here, over nothing. `off` is whether it may be taken off.
    Set { off: bool },
    /// Set here for all that take it from here, and theirs to lose: `off` names what the mark
    /// that takes it off does.
    SetForAll { off: &'a str },
    /// Empty, and what holds it is waited for until it isn't.
    Needed,
    /// Empty, which the box says the meaning of.
    Empty,
    /// Stated by what lies under: `from` in words. `off` is whether it may be taken off here.
    Inherited { from: &'a str, off: bool },
    /// Set here over what lies under: `back` says which value returns, and whose it is.
    Changed { back: &'a str },
    /// Taken off here, though something under states one: `gone` says so.
    TakenOff { gone: &'a str },
    /// What several things edited as one hold apart, `said` where the box can't say it.
    Mixed { said: Option<&'a str> },
    /// Held by some of several things edited as one, as `said` counts them.
    HeldBySome { said: &'a str },
    /// Empty where it can't stay so: `offered` is whether another place has a value to take.
    Lacking { offered: bool },
    /// Never set here, as `said` tells.
    NotHere { said: &'a str },
}

/// What a mark beside a field was pressed to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldAct {
    TakeOff,
    BackToInherited,
    AddToAll,
    TakeOffered,
}

/// Whether a form has room for what stands beside and under a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldRoom {
    /// The source beside the box and the description under it.
    #[default]
    Page,
    /// The mark alone beside a box that spreads over its row, and the description under it.
    Spread,
    /// A narrow column: the mark alone beside the box, and the rest under the pointer.
    Narrow,
    /// A narrow column, for a box whose value is a name or an expression: it takes a line of its own
    /// under the label wherever the room beside the label would cut names short.
    Named,
    /// A node of a diagram, as narrow as its fields can be: each stands beside its label.
    Node,
}

impl FieldRoom {
    pub(crate) fn is_narrow(self) -> bool {
        matches!(self, FieldRoom::Narrow | FieldRoom::Named | FieldRoom::Node)
    }
}

pub struct FieldRow<'a> {
    pub label: &'a str,
    /// What the value is for.
    pub about: Option<&'a str>,
    pub state: FieldState<'a>,
    /// Why the value typed can't be.
    pub refused: Option<&'a str>,
    /// How wide the box is, or as wide as the room allows.
    pub width: Option<f32>,
    pub room: FieldRoom,
}

pub struct FieldShown {
    pub rect: Rect,
    /// The box its value is set in.
    pub boxed: Rect,
    pub beside: Beside,
}

pub const BACK_TO_INHERITED: &str = "Back to inherited";
pub const ADD_TO_ALL: &str = "Add to all";
pub const TAKE_OFFERED: &str = "Take the starter's value";

impl FieldRow<'_> {
    pub fn show(mut self, ui: &mut Ui, control: impl FnOnce(&mut Ui)) -> FieldShown {
        let labels = labels(ui, self.room);
        let aside = match self.room {
            FieldRoom::Page => {
                let boxed = self.width.unwrap_or(LEAST_NAME).min(MOST_KEPT);
                let left = ui.available_width() - labels - 2.0 * GAP - boxed;
                if left < LEAST_ASIDE {
                    self.room = FieldRoom::Spread;
                    NARROW_ASIDE
                } else {
                    left.min(PAGE_ASIDE)
                }
            }
            _ => NARROW_ASIDE,
        };
        let beside_label = ui.available_width() - labels - aside - 2.0 * GAP;
        let above = self.room == FieldRoom::Named && beside_label < LEAST_NAME;
        let labels = if above { 0.0 } else { labels };
        let mut beside = Beside::default();
        let mut boxed = Rect::NOTHING;
        let shown = ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let room = ui.available_width();
            let gaps = if above { GAP } else { 2.0 * GAP };
            let widest = (room - labels - aside - gaps).max(LEAST_BOX);
            let instead = match self.state {
                FieldState::TakenOff { gone } => Some(gone),
                FieldState::NotHere { said } => Some(said),
                _ => None,
            };
            let width = match (instead, self.width) {
                (Some(instead), _) => {
                    let words = egui::WidgetText::from(face::small(instead)).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        f32::INFINITY,
                        egui::TextStyle::Body,
                    );
                    words.size().x.min(widest)
                }
                (_, Some(width)) => width.min(widest),
                (_, None) => widest,
            };
            if above {
                self.label(ui, room, 0.0);
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                if !above {
                    self.label(ui, labels, CONTROL_HEIGHT);
                }
                let faded = matches!(self.state, FieldState::Inherited { .. });
                let set = ui.allocate_ui_with_layout(
                    Vec2::new(width, CONTROL_HEIGHT),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_max_width(width);
                        ui.set_min_height(CONTROL_HEIGHT);
                        if let Some(instead) = instead {
                            ui.set_height(CONTROL_HEIGHT);
                            ui.horizontal_centered(|ui| {
                                ui.add(Label::new(face::small(instead)).truncate());
                            });
                            return;
                        }
                        if faded {
                            ui.multiply_opacity(INHERITED);
                        }
                        control(ui);
                    },
                );
                boxed = set.response.rect;
                let left = ui.available_width().max(NARROW_ASIDE);
                beside = beside_of(ui, self.label, self.state, self.room, left);
            });
            self.under(ui, labels);
        });
        FieldShown {
            rect: shown.response.rect,
            boxed,
            beside,
        }
    }

    /// The label within `width`, its first line in the middle of `height` where that is taller.
    fn label(&self, ui: &mut Ui, width: f32, height: f32) {
        let words = egui::WidgetText::from(theme::muted(self.label).color(ink::INK)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Body,
        );
        let line = words.rows.first().map_or(0.0, |row| row.height());
        let over = (height - line).max(0.0);
        let size = Vec2::new(width, words.size().y + over);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let mut within = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        within.add(Label::new(words));
        if self.room.is_narrow()
            && let Some(about) = self.about
        {
            response.on_hover_text(about);
        }
    }

    /// The line under the box: why the value can't be, or what it is for.
    fn under(&self, ui: &mut Ui, labels: f32) {
        let counted = match (self.state, self.about) {
            (FieldState::HeldBySome { said }, Some(about)) => Some(format!("{said} · {about}")),
            (FieldState::HeldBySome { said }, None) => Some(said.to_owned()),
            _ => None,
        };
        let about = counted.as_deref().or(self.about);
        let about = about.filter(|_| !self.room.is_narrow());
        if self.refused.is_none() && about.is_none() {
            return;
        }
        ui.horizontal_top(|ui| {
            if labels > 0.0 {
                ui.add_space(labels + GAP);
            }
            ui.vertical(|ui| match (self.refused, about) {
                (Some(reason), _) => refusal(ui, reason),
                (None, Some(about)) => {
                    ui.add(Label::new(face::small_faint(about)).wrap());
                }
                _ => {}
            });
        });
        if !self.room.is_narrow() {
            ui.add_space(4.0);
        }
    }
}

/// Has the boxes of the fields `add` draws begin on one line, however deep the parts they are in
/// are set in.
pub fn aligned<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let info = egui::UiStackInfo::default().with_tag(ALIGNED);
    ui.scope_builder(UiBuilder::new().ui_stack_info(info), add)
}

const ALIGNED: &str = "the boxes of fields begin on one line";

/// How wide the labels of fields stand here.
pub fn labels(ui: &Ui, room: FieldRoom) -> f32 {
    let whole = match room {
        FieldRoom::Page | FieldRoom::Spread => PAGE_LABELS,
        FieldRoom::Narrow | FieldRoom::Named => NARROW_LABELS,
        FieldRoom::Node => return NODE_LABELS,
    };
    let mut around = ui.stack().iter();
    let around = around.find(|around| around.info.tags.contains(ALIGNED));
    let set_in = around.map_or(0.0, |around| ui.max_rect().left() - around.max_rect.left());
    (whole - set_in.max(0.0)).max(LEAST_LABELS)
}

/// The least a label has where its part is set in far.
const LEAST_LABELS: f32 = 64.0;

/// What `add` draws under the box of the field just shown, in line with it.
pub fn under_box<R>(ui: &mut Ui, room: FieldRoom, add: impl FnOnce(&mut Ui) -> R) -> R {
    let labels = labels(ui, room);
    ui.horizontal_top(|ui| {
        ui.add_space(labels + GAP);
        ui.vertical(add).inner
    })
    .inner
}

/// Why something can't be, with the sign of it.
pub fn refusal(ui: &mut Ui, reason: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        glyph::show(ui, Mark::Warning, 14.0, theme::DANGER);
        ui.add(Label::new(face::small(reason).color(theme::DANGER)).wrap());
    });
}

/// What stands beside a value that comes from somewhere else or may go.
#[derive(Clone, Copy, Debug, Default)]
pub struct Beside {
    /// The mark that takes the value off or brings the inherited one back.
    pub mark: Option<Rect>,
    /// The button that adds it to all, or takes the value another place offers.
    pub offer: Option<Rect>,
    pub act: Option<FieldAct>,
}

/// What stands beside the value called `label` in the state `state`, within `width`.
pub fn beside_of(
    ui: &mut Ui,
    label: &str,
    state: FieldState,
    room: FieldRoom,
    width: f32,
) -> Beside {
    let mut beside = Beside::default();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, CONTROL_HEIGHT), Sense::hover());
    let mut ui = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.x = 5.0;
    let wordy = room == FieldRoom::Page;
    let act = |beside: &mut Beside, pressed: Response, act: FieldAct| {
        beside.mark = Some(pressed.rect);
        if pressed.clicked() {
            beside.act = Some(act);
        }
    };
    match state {
        FieldState::Set { off: false } | FieldState::Empty => {}
        FieldState::Set { off: true } => {
            act(&mut beside, take_off(ui, label), FieldAct::TakeOff);
        }
        FieldState::SetForAll { off } => {
            act(&mut beside, controls::remove(ui, off), FieldAct::TakeOff);
        }
        FieldState::Needed => {
            if wordy {
                controls::pill(ui, "needed", Pill::Rubric);
            } else {
                glyph::show(ui, Mark::Warning, 14.0, theme::DANGER);
                response.on_hover_text("Needed");
            }
        }
        FieldState::Inherited { from, off } => {
            if wordy {
                let cross = if off { CROSS } else { 0.0 };
                let widest = ui.available_width() - cross;
                ui.scope(|ui| {
                    ui.set_max_width(widest);
                    ui.add(Label::new(face::small_faint(from)).truncate());
                });
            }
            if off {
                let pressed = take_off(ui, label);
                if !wordy {
                    pressed.clone().on_hover_text(from);
                }
                act(&mut beside, pressed, FieldAct::TakeOff);
            } else if !wordy {
                response.on_hover_text(from);
            }
        }
        FieldState::Changed { back } => {
            let words = if wordy { back } else { "" };
            let pressed = back_to(ui, words, &format!("{BACK_TO_INHERITED}: {back}"));
            act(&mut beside, pressed, FieldAct::BackToInherited);
        }
        FieldState::TakenOff { gone } => {
            let words = if wordy { BACK_TO_INHERITED } else { "" };
            let pressed = back_to(ui, words, &format!("{BACK_TO_INHERITED}: {gone}"));
            act(&mut beside, pressed, FieldAct::BackToInherited);
        }
        FieldState::Mixed { said: Some(said) } if wordy => {
            ui.add(Label::new(face::small_faint(said)).truncate());
        }
        FieldState::Mixed { said } => {
            if let Some(said) = said {
                response.on_hover_text(said);
            }
        }
        FieldState::HeldBySome { said } => {
            let add = if wordy {
                controls::button(ui, ADD_TO_ALL)
            } else {
                glyph::button(ui, Mark::Plus, 14.0, ink::INK2, ADD_TO_ALL)
            };
            beside.offer = Some(add.rect);
            if add.on_hover_text(said).clicked() {
                beside.act = Some(FieldAct::AddToAll);
            }
            act(&mut beside, take_off(ui, label), FieldAct::TakeOff);
        }
        FieldState::Lacking { offered: true } if wordy => {
            let take = controls::button(ui, TAKE_OFFERED);
            beside.offer = Some(take.rect);
            if take.clicked() {
                beside.act = Some(FieldAct::TakeOffered);
            }
        }
        FieldState::Lacking { .. } => {
            glyph::show(ui, Mark::Warning, 14.0, theme::DANGER);
        }
        FieldState::NotHere { .. } => {}
    }
    beside
}

/// One of the things a field may be set to.
#[derive(Clone, Copy, Debug)]
pub struct Choice<'a> {
    pub title: &'a str,
    pub about: Option<&'a str>,
}

/// The answers *No* and *Yes* side by side, the one that stands pressed in: which was pressed now.
/// `name` is what the question is called.
pub fn yes_or_no(ui: &mut Ui, name: &str, stands: Option<bool>) -> (Response, Option<bool>) {
    let mut pressed = None;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut answers = [false, true];
        // They read from left to right wherever they are laid from the right.
        if ui.layout().prefer_right_to_left() {
            answers.reverse();
        }
        for yes in answers {
            if answer(ui, name, yes, stands == Some(yes)).clicked() {
                pressed = Some(yes);
            }
        }
    });
    (
        row.response,
        pressed.filter(|pressed| stands != Some(*pressed)),
    )
}

/// How wide the two answers of [`yes_or_no`] stand.
pub const YES_OR_NO: f32 = 2.0 * ANSWER;
const ANSWER: f32 = 38.0;

fn answer(ui: &mut Ui, name: &str, yes: bool, on: bool) -> Response {
    let title = if yes { "Yes" } else { "No" };
    let ink = if on { ink::RUBRIC } else { ink::INK2 };
    let size = Vec2::new(ANSWER, CONTROL_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let said = format!("{name}: {title}");
        WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, said)
    });
    let radius = controls::RADIUS as u8;
    let (left, right) = if yes { (0, radius) } else { (radius, 0) };
    let corners = egui::CornerRadius {
        nw: left,
        sw: left,
        ne: right,
        se: right,
    };
    let fill = match (on, response.hovered()) {
        (true, _) => ink::LIGHT,
        (false, true) => ink::ink_wash(0.08),
        (false, false) => ink::ink_wash(0.03),
    };
    let edge = if on { ink::INK2 } else { theme::BORDER };
    ui.painter().rect(
        rect,
        corners,
        fill,
        egui::Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        title,
        face::TextRole::Body.font_id(),
        ink,
    );
    if response.has_focus() {
        controls::focus_ring(ui.painter(), rect, corners);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A dropdown of the kinds `choices` a thing may be of, no wider than the longest of their names:
/// which was picked now. What the one that stands brings of its own goes beside it.
pub fn kinds(
    ui: &mut Ui,
    name: &str,
    choices: &[Choice],
    picked: Option<usize>,
) -> (Response, Option<usize>) {
    let widest = kinds_width(ui, choices.iter().map(|choice| choice.title));
    kinds_within(ui, name, choices, picked, widest)
}

/// As [`kinds`], no wider than the name that shows, for where the room beside it is scarce.
pub fn kinds_close(
    ui: &mut Ui,
    name: &str,
    choices: &[Choice],
    picked: Option<usize>,
) -> (Response, Option<usize>) {
    let shown = picked.map_or(CHOOSE, |picked| choices[picked].title);
    let width = kinds_width(ui, std::iter::once(shown));
    kinds_within(ui, name, choices, picked, width)
}

fn kinds_within(
    ui: &mut Ui,
    name: &str,
    choices: &[Choice],
    picked: Option<usize>,
    width: f32,
) -> (Response, Option<usize>) {
    let shown = match picked {
        Some(picked) => egui::RichText::new(choices[picked].title),
        None => theme::muted(CHOOSE),
    };
    let width = width.min(ui.available_width().max(LEAST_KINDS));
    ui.push_id(name, |ui| dropdown(ui, name, shown, width, choices, picked))
        .inner
}

/// A dropdown of the `kinds` a thing may be of, each called by `title`, that sets which it `is`:
/// whether another was picked now.
pub fn kind_of<T: Copy + PartialEq, S: AsRef<str>>(
    ui: &mut Ui,
    name: &str,
    kinds: &[T],
    title: impl Fn(T) -> S,
    is: &mut T,
) -> (Response, bool) {
    let titles: Vec<S> = kinds.iter().map(|kind| title(*kind)).collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice {
            title: title.as_ref(),
            about: None,
        })
        .collect();
    let stands = kinds.iter().position(|kind| kind == is);
    let (response, picked) = self::kinds(ui, name, &choices, stands);
    if let Some(picked) = picked {
        *is = kinds[picked];
    }
    (response, picked.is_some())
}

/// How wide the dropdown of kinds called `titles` stands: the longest of them is whole in it.
pub fn kinds_width<'t>(ui: &Ui, titles: impl Iterator<Item = &'t str>) -> f32 {
    controls::combo_width(ui, titles).max(LEAST_KINDS)
}

/// What a dropdown nothing is picked in says.
pub const CHOOSE: &str = "Choose…";
const LEAST_KINDS: f32 = 84.0;

/// A dropdown of `choices`, each with what it is under its title, `width` wide and showing `shown`:
/// which was picked now. `name` is what the whole is called.
pub fn dropdown(
    ui: &mut Ui,
    name: &str,
    shown: egui::RichText,
    width: f32,
    choices: &[Choice],
    picked: Option<usize>,
) -> (Response, Option<usize>) {
    let mut pressed = None;
    let explained = choices.iter().any(|choice| choice.about.is_some());
    let least = if explained {
        EXPLAINED
    } else {
        width.max(kinds_width(ui, choices.iter().map(|choice| choice.title)))
    };
    let combo = controls::combo(ui.id().with("choices"))
        .named(name)
        .width(width)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.set_min_width(least);
            for (index, choice) in choices.iter().enumerate() {
                let mut words = egui::text::LayoutJob::default();
                let title = face::TextRole::Body.format(ink::INK);
                words.append(choice.title, 0.0, title);
                if let Some(about) = choice.about {
                    let small = face::TextRole::Small.format(ink::INK3);
                    words.append(&format!("\n{about}"), 0.0, small);
                }
                words.wrap.max_width = least.max(ui.available_width()) - 16.0;
                let row = controls::lit_line(picked == Some(index), words)
                    .wrap()
                    .min_size(Vec2::new(ui.available_width(), 0.0));
                let row = ui.add(row);
                row.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        true,
                        picked == Some(index),
                        choice.title,
                    )
                });
                if row.clicked() {
                    pressed = Some(index);
                }
            }
        });
    (
        combo.response,
        pressed.filter(|pressed| picked != Some(*pressed)),
    )
}

/// The least room a list of choices takes that says what each is.
const EXPLAINED: f32 = 300.0;

/// The dropdown of a value called `name` that is not set, showing the `words` for that: whether it
/// was picked to be `set`, as that is called.
pub fn unset(ui: &mut Ui, name: &str, words: &str, set: &str) -> bool {
    let choices = [words, set].map(|title| Choice { title, about: None });
    kinds(ui, name, &choices, Some(0)).1 == Some(1)
}

/// Rings the box at `rect` as holding what can't be.
pub fn refuse(ui: &Ui, rect: Rect) {
    let ring = controls::ring(rect, controls::RADIUS, theme::DANGER);
    ui.painter().add(ring);
}

fn take_off(ui: &mut Ui, label: &str) -> Response {
    let said = format!("Take off {}", label.to_lowercase());
    controls::remove(ui, &said)
}

/// The arrow that brings back what lies under, before `words`, called `said`.
fn back_to(ui: &mut Ui, words: &str, said: &str) -> Response {
    let text = egui::WidgetText::from(face::small(words)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (ui.available_width() - ARROW - 4.0).max(0.0),
        egui::TextStyle::Small,
    );
    let gap = if words.is_empty() { 0.0 } else { 4.0 };
    let size = Vec2::new(ARROW + gap + text.size().x, CONTROL_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), said));
    let color = if response.hovered() {
        ink::INK
    } else {
        ink::INK2
    };
    let arrow = Rect::from_min_size(rect.min, Vec2::new(ARROW, rect.height()));
    let square = Rect::from_center_size(arrow.center(), Vec2::splat(ARROW - 2.0));
    Mark::Undo.paint(ui.painter(), square, color);
    let at = egui::pos2(arrow.right() + gap, rect.center().y - text.size().y / 2.0);
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    if response.has_focus() {
        controls::focus_ring(ui.painter(), rect, controls::RADIUS);
    }
    response
        .on_hover_text(said)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

const PAGE_LABELS: f32 = 150.0;
const PAGE_ASIDE: f32 = 176.0;
/// The least words beside a box can be read in: with less, the box takes the room.
const LEAST_ASIDE: f32 = 90.0;
/// How much of its width a box keeps before words beside it do.
const MOST_KEPT: f32 = 260.0;
const NARROW_LABELS: f32 = 112.0;
const NODE_LABELS: f32 = 72.0;
const NARROW_ASIDE: f32 = 18.0;
const LEAST_BOX: f32 = 80.0;
/// The least room a box that shows a name, with its icon and the way to its page, stands beside
/// its label in.
const LEAST_NAME: f32 = 200.0;
const GAP: f32 = 8.0;
const ARROW: f32 = 16.0;
const CROSS: f32 = 22.0;
/// How strongly a value stated elsewhere shows beside one stated here.
pub const INHERITED: f32 = 0.6;

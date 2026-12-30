//! The model editor: a look's options in a column, grouped by what they frame, and the open
//! option's choices as pictures, swatches or a slider. The same component edits a look wherever
//! one is made or changed: the character creator, the window a script opens a look for change
//! in, and the game editor's views. Whoever holds it draws the look itself.

use std::collections::BTreeSet;

use ui::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui};
use ui::egui::{UiBuilder, Vec2};
use ui::face::{Face, TextRole};
use ui::keys::KeyCap;
use ui::{controls, dialog, ink, pick};

use super::appearance::{Appearance, BodySize};
use super::body::SizeRange;
use super::look::{self, LookChoice, LookFraming, LookOption, LookOptionOf, LookPicked};
use super::portrait::ActorPortraits;
use super::skeleton::LookOptionKey;
use crate::core::content::Content;
use crate::core::math::Rng;
use crate::core::units::Seconds;
use crate::systems::messages::{self, messages};

messages! {
    /// What the model editor says of a look and its options.
    pub struct LookMessages {
        /// The heading over the options that frame the face.
        face,
        /// The heading over the options that frame the whole body.
        body,
        /// The option that chooses the body.
        body_option,
        /// The option that chooses how large the body stands.
        size_option,
        /// How many choices the open option offers, `{count}`.
        choices(count: Number),
        /// How many colours the open option offers, `{count}`.
        colours(count: Number),
        /// The choice of an option that lays nothing of its own, so the body's own shows.
        plain,
        /// A choice of the option `{option}`, by its number `{number}`.
        choice(option: Text, number: Number),
        /// A body to choose, by its number `{number}`.
        body_choice(number: Number),
        /// What a look made by hand holds that no choice offers.
        custom,
        /// What a screen reader names the lock on the option `{option}`.
        keep_option(option: Text),
        /// The note that a new body `{body}` sent the option `{option}` back to its plain choice.
        went_back(option: Text, body: Text),
        /// The button that changes every option not locked.
        randomize,
        /// The button that puts the look back as it was when it opened.
        reset,
        /// The title of the dialog that asks before a reset.
        reset_title,
        /// What the dialog that asks before a reset says it does.
        reset_body,
        /// The button that keeps the look as it is.
        cancel,
        /// The check that shows what the body wears.
        show_equipment,
        /// The hint that dragging turns the body.
        drag_to_turn,
        /// A body's size, `{size}` times its own.
        size(size: Number),
        /// The title of the window a look is changed in.
        change_title,
        /// The button that asks for the look made in the window.
        apply,
        /// What the window says when the game refused the look's `{option}`.
        refused(option: Text),
        /// What the window says when the game refused the look for what no option offers.
        refused_look,
    }
}

/// An open model editor: which option is open, which are locked, how far its list is scrolled, and
/// the look it opened on, which Reset puts back.
pub struct ModelEditor {
    open: Option<LookOptionKey>,
    locks: BTreeSet<LookOptionKey>,
    scroll: f32,
    resetting: bool,
    note: Option<Note>,
    opened: Appearance,
    rng: Rng,
}

/// What the editor has to draw and to know beyond the look: the game, the pictures of choices,
/// which options it offers, and the key that randomizes where one does.
pub struct ModelEditorCx<'a> {
    pub content: &'a Content,
    pub pictures: &'a mut dyn LookPictures,
    /// The options it offers: every one when empty.
    pub only: &'a [LookOptionKey],
    /// The key that randomizes, shown while pressing it would, and whether it was pressed.
    pub randomize_key: Option<KeyCap>,
    pub randomize_pressed: bool,
}

/// Where the model editor's pictures of choices come from.
pub trait LookPictures {
    /// The picture of `look` framed as `framing` asks, once there is one; asking for it has it
    /// made.
    fn picture(&mut self, look: &Appearance, framing: LookFraming) -> Option<egui::TextureId>;
}

impl LookPictures for ActorPortraits {
    fn picture(&mut self, look: &Appearance, framing: LookFraming) -> Option<egui::TextureId> {
        self.ask_framed(look, framing);
        self.framed(look, framing)
    }
}

/// A note shown for a while: what a change of body sent back.
struct Note {
    lines: Vec<String>,
    until: f64,
}

impl ModelEditor {
    /// An editor opened on `look`, on the option keyed `first`, or the first it offers.
    pub fn new(look: &Appearance, first: Option<&LookOptionKey>) -> ModelEditor {
        ModelEditor {
            open: first.cloned(),
            locks: BTreeSet::new(),
            scroll: 0.0,
            resetting: false,
            note: None,
            opened: look.clone(),
            rng: Rng::from_entropy(),
        }
    }

    /// Starts over from `look`, which Reset puts back from then on.
    pub fn reopen(&mut self, look: &Appearance) {
        self.opened = look.clone();
        self.note = None;
        self.resetting = false;
    }

    /// The look the editor opened on.
    pub fn opened(&self) -> &Appearance {
        &self.opened
    }

    /// Whether a dialog of the editor holds the keys.
    pub fn asking(&self) -> bool {
        self.resetting
    }

    /// The option open, of those `look` offers.
    pub fn open_option(
        &self,
        content: &Content,
        look: &Appearance,
        only: &[LookOptionKey],
    ) -> Option<LookOption> {
        let offered = offered(content, look, only);
        self.open
            .as_ref()
            .and_then(|key| offered.iter().find(|option| option.key == *key))
            .or(offered.first())
            .cloned()
    }

    /// Where the look is framed while the open option is.
    pub fn framing(
        &self,
        content: &Content,
        look: &Appearance,
        only: &[LookOptionKey],
    ) -> LookFraming {
        self.open_option(content, look, only)
            .map_or(LookFraming::Body, |option| {
                look::framing(content, look, &option)
            })
    }

    /// Opens the option keyed `key`.
    pub fn open(&mut self, key: &LookOptionKey) {
        self.open = Some(key.clone());
    }

    /// Draws the options and the open option's choices in what `ui` has left; `look` changes in
    /// place. Says whether it changed.
    pub fn show(&mut self, ui: &mut Ui, mut cx: ModelEditorCx, look: &mut Appearance) -> bool {
        let words = &messages::of(cx.content).look;
        let room = ui.available_rect_before_wrap();
        let column = (room.width() * 0.3).clamp(150.0, 220.0);
        let list = Rect::from_min_size(room.min, Vec2::new(column, room.height()));
        let pane = Rect::from_min_max(Pos2::new(list.max.x + GAP, room.min.y), room.max);
        let before = look.clone();
        let offered = offered(cx.content, look, cx.only);
        self.options(ui, cx.content, words, &offered, look, list);
        if let Some(option) = self.open_option(cx.content, look, cx.only) {
            self.pane(ui, &mut cx, words, &option, look, pane);
        }
        if cx.randomize_pressed && !self.resetting {
            self.randomize(cx.content, &offered, look);
        }
        if self.resetting {
            self.reset_dialog(ui.ctx(), words, look);
        }
        ui.allocate_rect(room, Sense::hover());
        *look != before
    }

    /// The note of what a change of body sent back, at the foot of `rect`, while it lasts.
    pub fn show_note(&self, ui: &Ui, rect: Rect) {
        let Some(note) = &self.note else {
            return;
        };
        if ui.input(|input| input.time) > note.until {
            return;
        }
        let text = note.lines.join("\n");
        let painter = ui.painter();
        let galley = painter.layout(
            text,
            TextRole::Body.font_id(),
            ink::INK,
            (rect.width() - 48.0).min(420.0),
        );
        let card = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.max.y - 64.0 - galley.size().y / 2.0),
            galley.size() + Vec2::new(28.0, 20.0),
        );
        painter
            .add(ui::sheet::shadow(ui::sheet::Depth::Front).as_shape(card, CornerRadius::same(4)));
        painter.rect(
            card,
            CornerRadius::same(4),
            ink::CREAM,
            Stroke::new(1.0, ink::ink_wash(0.3)),
            StrokeKind::Inside,
        );
        painter.galley(card.min + Vec2::new(14.0, 10.0), galley, ink::INK);
        ui.ctx().request_repaint();
    }

    fn options(
        &mut self,
        ui: &mut Ui,
        content: &Content,
        words: &LookMessages,
        offered: &[LookOption],
        look: &Appearance,
        list: Rect,
    ) {
        let open = self
            .open_option(content, look, &[])
            .filter(|open| offered.contains(open))
            .or(offered.first().cloned());
        let mut entries: Vec<Entry> = Vec::new();
        for framing in [LookFraming::Face, LookFraming::Body] {
            let framed: Vec<&LookOption> = offered
                .iter()
                .filter(|option| look::framing(content, look, option) == framing)
                .collect();
            if !framed.is_empty() {
                entries.push(Entry::Heading(framing));
                entries.extend(framed.into_iter().map(Entry::Option));
            }
        }
        let tall: f32 = entries.iter().map(Entry::height).sum();
        let beyond = (tall - list.height()).max(0.0);
        if ui.rect_contains_pointer(list) {
            self.scroll -= ui.input(|input| input.smooth_scroll_delta.y);
        }
        self.scroll = self.scroll.clamp(0.0, beyond);
        let painter = ui.painter_at(list.expand2(Vec2::new(4.0, 0.0)));
        let mut y = list.min.y - self.scroll;
        for entry in entries {
            let height = entry.height();
            let at = y;
            y += height;
            let option = match entry {
                Entry::Heading(framing) => {
                    let heading = match framing {
                        LookFraming::Face => words.face(),
                        LookFraming::Body => words.body(),
                    };
                    painter.text(
                        Pos2::new(list.min.x + 12.0, at + height - 6.0),
                        Align2::LEFT_BOTTOM,
                        heading.to_uppercase(),
                        Face::BookMedium.id(11.0),
                        ink::INK3,
                    );
                    continue;
                }
                Entry::Option(option) => option,
            };
            let row = Rect::from_min_size(Pos2::new(list.min.x, at), Vec2::new(list.width(), ROW));
            if !list.intersects(row) {
                continue;
            }
            let id = ui.id().with(("look option", &option.key));
            let response = ui.interact(row.intersect(list), id, Sense::click());
            let is_open = open.as_ref() == Some(option);
            if is_open {
                painter.rect_filled(row, CornerRadius::same(4), ink::ink_wash(0.09));
                painter.rect_filled(
                    Rect::from_min_size(row.min, Vec2::new(3.0, row.height())),
                    CornerRadius::same(1),
                    ink::OCHRE,
                );
            } else if response.hovered() {
                painter.rect_filled(row, CornerRadius::same(4), ink::ink_wash(0.04));
            }
            let font = if is_open {
                Face::BookMedium.id(16.0)
            } else {
                Face::Book.id(16.0)
            };
            // Rows fade toward an end of the list that more of it lies beyond, so a row cut there
            // reads as one to scroll to.
            let reach = FADE + ROW / 2.0;
            let below = if self.scroll < beyond {
                (list.max.y - row.center().y) / reach
            } else {
                1.0
            };
            let above = if self.scroll > 0.0 {
                (row.center().y - list.min.y) / reach
            } else {
                1.0
            };
            let shade = below.min(above).clamp(0.15, 1.0);
            let label = option.label(words);
            painter.text(
                Pos2::new(row.min.x + 12.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                ink::INK.gamma_multiply(shade),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_open, label)
            });
            if response.clicked() {
                self.open = Some(option.key.clone());
            }
            let lock = Rect::from_center_size(
                Pos2::new(row.max.x - 20.0, row.center().y),
                Vec2::new(30.0, 22.0),
            );
            let locked = self.locks.contains(&option.key);
            let lock_response = ui.interact(lock.intersect(list), id.with("lock"), Sense::click());
            let keep = words.keep_option(label);
            lock_response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, locked, &keep)
            });
            if locked || response.hovered() || lock_response.hovered() || is_open {
                pick::padlock(&painter, lock, locked, lock_response.hovered());
            }
            if lock_response.clicked() {
                if locked {
                    self.locks.remove(&option.key);
                } else {
                    self.locks.insert(option.key.clone());
                }
            }
        }
    }

    fn pane(
        &mut self,
        ui: &mut Ui,
        cx: &mut ModelEditorCx,
        words: &LookMessages,
        option: &LookOption,
        look: &mut Appearance,
        rect: Rect,
    ) {
        let painter = ui.painter_at(rect.expand(6.0));
        painter.text(
            rect.min + Vec2::new(0.0, 2.0),
            Align2::LEFT_TOP,
            option.label(words),
            TextRole::NoteTitle.font_id(),
            ink::INK,
        );
        let choices = look::choices(cx.content, option, look);
        let counted = match option.of {
            LookOptionOf::Paint { .. } => words.colours(choices.len()),
            LookOptionOf::Size(_) => String::new(),
            _ => words.choices(choices.len()),
        };
        painter.text(
            Pos2::new(rect.max.x, rect.min.y + 6.0),
            Align2::RIGHT_TOP,
            counted,
            TextRole::Small.font_id(),
            ink::INK3,
        );
        let (reads, key) = (words.randomize(), cx.randomize_key.clone());
        let key = key.as_ref();
        let beside =
            controls::keyed_width(ui, reads, key) + controls::keyed_width(ui, words.reset(), None);
        let stacked = beside + FOOT_GAP > rect.width();
        let foot_height = if stacked { 2.0 * FOOT } else { FOOT };
        let body = Rect::from_min_max(
            Pos2::new(rect.min.x, rect.min.y + 40.0),
            Pos2::new(rect.max.x, rect.max.y - foot_height - FOOT_GAP),
        );
        let now = ui.input(|input| input.time);
        match &option.of {
            LookOptionOf::Paint { .. } => {
                self.swatches(ui, cx.content, words, option, &choices, look, body)
            }
            LookOptionOf::Size(range) => size_slider(ui, words, look, *range, body),
            _ => self.tiles(ui, cx, words, option, &choices, look, body, now),
        }
        let foot = Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - foot_height), rect.max);
        ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
            let layout = if stacked {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Center)
            };
            ui.with_layout(layout, |ui| {
                if controls::keyed(ui, reads, key, true).clicked() {
                    let offered = offered(cx.content, look, cx.only);
                    self.randomize(cx.content, &offered, look);
                }
                let mut reset = |ui: &mut Ui| {
                    if controls::button_if(ui, *look != self.opened, words.reset()).clicked() {
                        self.resetting = true;
                    }
                };
                if stacked {
                    reset(ui);
                } else {
                    let end = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(end, reset);
                }
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn tiles(
        &mut self,
        ui: &mut Ui,
        cx: &mut ModelEditorCx,
        words: &LookMessages,
        option: &LookOption,
        choices: &[LookChoice],
        look: &mut Appearance,
        rect: Rect,
        now: f64,
    ) {
        let content = cx.content;
        let framing = look::framing(content, look, option);
        let picked = look::picked(content, option, look);
        let cell = Vec2::new(TILE, TILE + LABEL_ROOM);
        let shown = choices.len() + usize::from(picked == LookPicked::Custom);
        let mut chosen = None;
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("look tiles", &option.key))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let width = ui.available_width();
                    let across = ((width + TILE_GAP) / (cell.x + TILE_GAP)).floor().max(1.0);
                    let across = across as usize;
                    let rows = shown.div_ceil(across);
                    let (area, _) = ui.allocate_exact_size(
                        Vec2::new(width, rows as f32 * (cell.y + TILE_GAP)),
                        Sense::hover(),
                    );
                    let painter = ui.painter_at(area.expand(4.0));
                    let visible = ui.clip_rect();
                    for place in 0..shown {
                        let at = Pos2::new(
                            area.min.x + (place % across) as f32 * (cell.x + TILE_GAP),
                            area.min.y + (place / across) as f32 * (cell.y + TILE_GAP),
                        );
                        let frame = Rect::from_min_size(at, cell);
                        if !visible.intersects(frame) {
                            continue;
                        }
                        let choice = choices.get(place);
                        let selected = match choice {
                            Some(_) => picked == LookPicked::Choice(place),
                            None => true,
                        };
                        let label = match choice {
                            Some(_) => choice_label(words, option, choices, place),
                            None => words.custom().to_owned(),
                        };
                        let response = ui.interact(
                            frame,
                            ui.id().with((&option.key, "tile", place)),
                            Sense::click(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::RadioButton,
                                true,
                                selected,
                                &label,
                            )
                        });
                        let fill = if response.hovered() {
                            ink::LIGHT
                        } else {
                            ink::ink_wash(0.03)
                        };
                        let (width, edge) = if selected {
                            (2.5, ink::INK)
                        } else {
                            (1.0, ink::ink_wash(0.3))
                        };
                        painter.rect(
                            frame,
                            CornerRadius::same(5),
                            fill,
                            Stroke::new(width, edge),
                            StrokeKind::Inside,
                        );
                        let art =
                            Rect::from_min_size(at + Vec2::splat(4.0), Vec2::splat(TILE - 8.0));
                        let shown_look = choice.map_or_else(
                            || look.clone(),
                            |choice| look::with_choice(content, option, look, choice).0,
                        );
                        painter.rect_filled(art, CornerRadius::same(3), ink::ink_wash(WELL));
                        match cx.pictures.picture(&shown_look, framing) {
                            Some(texture) => {
                                painter.image(
                                    texture,
                                    art,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            None => pick::waiting_block(&painter, art),
                        }
                        if selected {
                            pick::check_badge(
                                &painter,
                                Pos2::new(frame.max.x - 9.0, frame.min.y + 9.0),
                            );
                        }
                        let font = if selected {
                            Face::BookMedium.id(12.5)
                        } else {
                            Face::Book.id(12.5)
                        };
                        painter.text(
                            Pos2::new(frame.center().x, frame.max.y - LABEL_ROOM / 2.0 - 1.0),
                            Align2::CENTER_CENTER,
                            &label,
                            font,
                            ink::INK,
                        );
                        if response.clicked() && !selected {
                            chosen = choice.cloned().map(|choice| (choice, label));
                        }
                    }
                });
        });
        if let Some((choice, label)) = chosen {
            let (changed, went_back) = look::with_choice(content, option, look, &choice);
            *look = changed;
            self.note = (!went_back.is_empty()).then(|| {
                let offered = look::offered_for(content, look);
                Note {
                    lines: went_back
                        .iter()
                        .filter_map(|key| offered.iter().find(|option| option.key == *key))
                        .map(|gone| words.went_back(gone.label(words), &label))
                        .collect(),
                    until: now + f64::from(NOTE_LASTS.0),
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn swatches(
        &mut self,
        ui: &mut Ui,
        content: &Content,
        words: &LookMessages,
        option: &LookOption,
        choices: &[LookChoice],
        look: &mut Appearance,
        rect: Rect,
    ) {
        let picked = look::picked(content, option, look);
        let painter = ui.painter_at(rect.expand(8.0));
        let label = option.label(words);
        let across = ((rect.width() + SWATCH_GAP) / (SWATCH + SWATCH_GAP))
            .floor()
            .max(1.0) as usize;
        let place_of = |place: usize| {
            Pos2::new(
                rect.min.x + SWATCH / 2.0 + (place % across) as f32 * (SWATCH + SWATCH_GAP),
                rect.min.y
                    + SWATCH / 2.0
                    + 4.0
                    + (place / across) as f32 * (SWATCH + SWATCH_GAP + 4.0),
            )
        };
        let mut named = None;
        let mut chosen = None;
        for (index, choice) in choices.iter().enumerate() {
            let LookChoice::Swatch(swatch) = choice else {
                continue;
            };
            let center = place_of(index);
            let disc = Rect::from_center_size(center, Vec2::splat(SWATCH));
            let response = ui.interact(
                disc,
                ui.id().with((&option.key, "swatch", index)),
                Sense::click(),
            );
            let selected = picked == LookPicked::Choice(index);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::RadioButton,
                    true,
                    selected,
                    format!("{label}, {}", swatch.label),
                )
            });
            pick::swatch(
                &painter,
                center,
                SWATCH,
                colour32(swatch.colour.0),
                selected,
                response.hovered(),
            );
            if response.hovered() || (selected && named.is_none()) {
                named = Some(swatch.label.clone());
            }
            if response.clicked() && !selected {
                chosen = Some(choice.clone());
            }
        }
        let mut places = choices.len();
        if picked == LookPicked::Custom {
            places += 1;
            if let LookOptionOf::Paint { paint, .. } = &option.of
                && let Some(colour) = look.colours.0.get(paint)
            {
                pick::swatch(
                    &painter,
                    place_of(choices.len()),
                    SWATCH,
                    colour32(colour.0),
                    true,
                    false,
                );
                named = named.or_else(|| Some(words.custom().into()));
            }
        }
        let rows = places.div_ceil(across).max(1);
        let below = rect.min.y + rows as f32 * (SWATCH + SWATCH_GAP + 4.0) + 10.0;
        if let Some(name) = named {
            painter.text(
                Pos2::new(rect.min.x, below),
                Align2::LEFT_TOP,
                name,
                Face::BookMedium.id(15.0),
                ink::INK,
            );
        }
        if let Some(choice) = chosen {
            *look = look::with_choice(content, option, look, &choice).0;
        }
    }

    fn randomize(&mut self, content: &Content, offered: &[LookOption], look: &mut Appearance) {
        let locked: Vec<LookOptionKey> = self
            .locks
            .iter()
            .cloned()
            .chain(
                look::offered_for(content, look)
                    .iter()
                    .filter(|option| !offered.contains(option))
                    .map(|option| option.key.clone()),
            )
            .collect();
        *look = look::randomized(content, look, &locked, &mut self.rng);
        self.note = None;
    }

    fn reset_dialog(&mut self, ctx: &egui::Context, words: &LookMessages, look: &mut Appearance) {
        let answer = dialog::modal(ctx, "reset look", 420.0, |ui| {
            dialog::title(ui, words.reset_title());
            ui.label(TextRole::Body.rich(words.reset_body()).color(ink::INK2));
            ui.add_space(10.0);
            dialog::AnswerRow::new(words.reset(), words.cancel())
                .danger(true)
                .show(ui)
        });
        match answer {
            Some(dialog::Answer::Confirm) => {
                *look = self.opened.clone();
                self.note = None;
                self.resetting = false;
            }
            Some(dialog::Answer::Cancel) => self.resetting = false,
            None => {}
        }
    }
}

/// The options `look` offers, or of them those `only` names.
fn offered(content: &Content, look: &Appearance, only: &[LookOptionKey]) -> Vec<LookOption> {
    look::offered_for(content, look)
        .into_iter()
        .filter(|option| only.is_empty() || only.contains(&option.key))
        .collect()
}

/// What a choice of `option` is called.
pub fn choice_label(
    words: &LookMessages,
    option: &LookOption,
    choices: &[LookChoice],
    index: usize,
) -> String {
    match &choices[index] {
        LookChoice::Plain => words.plain().to_owned(),
        LookChoice::Body(_) => words.body_choice(index + 1),
        LookChoice::Piece(_) => words.choice(option.label(words), index),
        LookChoice::Swatch(swatch) => swatch.label.to_string(),
    }
}

fn size_slider(
    ui: &mut Ui,
    words: &LookMessages,
    look: &mut Appearance,
    range: SizeRange,
    rect: Rect,
) {
    let row = Rect::from_min_size(
        rect.min + Vec2::new(0.0, 8.0),
        Vec2::new(rect.width().min(420.0), 30.0),
    );
    let mut size = look.size.0;
    ui.scope_builder(UiBuilder::new().max_rect(row), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = (row.width() - 100.0).max(120.0);
            controls::slider(ui, &mut size, range.from.0..=range.to.0);
            ui.label(TextRole::Body.rich(words.size(size)).color(ink::INK));
        });
    });
    look.size = BodySize(size);
}

fn colour32([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// A line of the options list: a heading over the options that frame one part of the body, or an
/// option.
enum Entry<'o> {
    Heading(LookFraming),
    Option(&'o LookOption),
}

impl Entry<'_> {
    fn height(&self) -> f32 {
        match self {
            Entry::Heading(_) => HEADING,
            Entry::Option(_) => ROW + 2.0,
        }
    }
}

const GAP: f32 = 22.0;
const ROW: f32 = 34.0;
const HEADING: f32 = 26.0;
const FADE: f32 = 30.0;
const TILE: f32 = 86.0;
/// How tall a row of what stands under the choices is, and how far apart they keep.
const FOOT: f32 = 34.0;
const FOOT_GAP: f32 = 18.0;
const TILE_GAP: f32 = 10.0;
const LABEL_ROOM: f32 = 22.0;
/// How deep the ground a choice's picture is shown on is inked: a mid tone, which a pale face and
/// pale hair stand out from as well as a dark one.
const WELL: f32 = 0.5;
/// How long the note of what a change of body sent back stays.
const NOTE_LASTS: Seconds = Seconds(4.5);
const SWATCH: f32 = 40.0;
const SWATCH_GAP: f32 = 16.0;

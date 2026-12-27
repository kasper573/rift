//! The creator's window, in the place of the list of characters: the steps in a bar at its top,
//! the open step under them, and the way back and on at its foot; with Cancel at the screen's
//! foot and Show equipment at its top, and a drag over the new character turning it.

use bevy::prelude::*;
use ui::egui::{self, Align2, Id, Pos2, Rect, Sense, UiBuilder, Vec2};
use ui::face::{Face, TextRole};
use ui::input::InputField;
use ui::keys::KeyCap;
use ui::sheet::{self, Sheet};
use ui::{controls, dialog, ink, panel, pick, slip};

use super::creator::{Creator, CreatorStep, Draft, Trouble, classes};
use super::{BOTTOM, Choice, MARGIN, NAME_SLACK, TURN_PER_POINT};
use crate::core::content::Content;
use crate::core::gui;
use crate::core::text::{SpanText, TextLook};
use crate::core::time;
use crate::core::units::Radians;
use crate::systems::GameSettings;
use crate::systems::actor::model_editor::ModelEditorCx;
use crate::systems::actor::portrait::ActorPortraits;
use crate::systems::input::map::{self, InputAction, InputMap};
use crate::systems::input::scope;
use crate::systems::item::inline::{self, InlineItem};
use crate::systems::messages;
use crate::systems::player::characters::CharacterNameVerdict;
use crate::systems::player::names;

/// The keys the creator names, each only while pressing it does what its hint says.
pub(crate) struct CreatorKeys {
    pub cancel: Option<KeyCap>,
    pub make: Option<KeyCap>,
    pub randomize: Option<KeyCap>,
    pub randomize_pressed: bool,
    pub submit: Option<egui::KeyboardShortcut>,
}

impl CreatorKeys {
    pub fn of(world: &World, creator: &Creator) -> CreatorKeys {
        let keys = world.resource::<InputMap>();
        let cap = |action| {
            scope::reads(world, action)
                .then(|| keys.cap(action))
                .flatten()
        };
        let free = !creator.discarding && !creator.editor.asking();
        let on_look = free && creator.step == CreatorStep::Look;
        CreatorKeys {
            cancel: cap(InputAction::Dismiss).filter(|_| free),
            make: cap(InputAction::PickChoice)
                .or_else(|| cap(InputAction::SubmitText))
                .filter(|_| free && creator.step == CreatorStep::Name),
            randomize: cap(InputAction::Randomize).filter(|_| on_look),
            randomize_pressed: on_look && map::just_pressed(world, InputAction::Randomize),
            submit: keys.shortcut(InputAction::SubmitText),
        }
    }
}

/// Draws the creator over `screen`, and says what the player asked of it beyond changing what it
/// holds.
pub(crate) fn draw(
    ui: &mut egui::Ui,
    world: &mut World,
    creator: &mut Creator,
    keys: &CreatorKeys,
    screen: Rect,
) -> Vec<Choice> {
    let content = world.resource::<Content>().clone();
    let messages = messages::of(&content);
    let words = &messages.characters;
    let mut asked = Vec::new();
    let window = Rect::from_min_max(
        Pos2::new(screen.max.x - PANE - MARGIN, screen.min.y + MARGIN),
        Pos2::new(screen.max.x - MARGIN, screen.max.y - MARGIN),
    );
    world
        .resource_mut::<gui::WidgetRects>()
        .0
        .insert(super::PANEL.to_owned(), window);
    let lineup = Rect::from_min_max(
        screen.min,
        Pos2::new(window.min.x - MARGIN, screen.max.y - BOTTOM),
    );
    let turn = ui.interact(lineup, Id::new("turn new character"), Sense::drag());
    if turn.dragged() {
        creator.turned = Radians(creator.turned.0 + turn.drag_delta().x * TURN_PER_POINT);
    }
    let painter = ui.painter().clone();
    let sheet = Sheet {
        title: Some(words.new_character()),
        closable: false,
        curl: false,
        depth: sheet::Depth::Front,
    };
    let body = sheet.paint(&painter, window).body;
    let foot = Rect::from_min_max(
        Pos2::new(body.min.x + 16.0, body.max.y - FOOT),
        Pos2::new(body.max.x - 16.0, body.max.y - 6.0),
    );
    painter.hline(body.x_range(), foot.min.y - 4.0, sheet::rule_stroke());
    if let Some(draft) = creator.offered.clone() {
        offer(ui, &content, creator, draft, body.shrink(16.0));
    } else {
        let bar = Rect::from_min_size(
            body.min + Vec2::new(16.0, 6.0),
            Vec2::new(body.width() - 32.0, 32.0),
        );
        step_bar(ui, &content, creator, bar);
        let pane = Rect::from_min_max(
            Pos2::new(body.min.x + 16.0, bar.max.y + 14.0),
            Pos2::new(body.max.x - 16.0, foot.min.y - 10.0),
        );
        match creator.step {
            CreatorStep::Class => class_step(ui, world, &content, creator, pane),
            CreatorStep::Look => look_step(ui, world, &content, creator, keys, pane),
            CreatorStep::Name => {
                if name_step(ui, world, &content, creator, keys, pane) {
                    asked.push(Choice::Make);
                }
            }
        }
        footing(ui, &content, creator, keys, foot, &mut asked);
    }
    let corner = Rect::from_min_max(
        Pos2::new(screen.min.x + MARGIN, screen.max.y - MARGIN - 60.0),
        Pos2::new(lineup.center().x, screen.max.y - MARGIN),
    );
    ui.scope_builder(UiBuilder::new().max_rect(corner), |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Max), |ui| {
            slip::show(ui, |ui| {
                ui.horizontal(|ui| {
                    let cancel = messages.interface.cancel();
                    if controls::keyed(ui, cancel, keys.cancel.as_ref(), !creator.making())
                        .clicked()
                    {
                        asked.push(Choice::LeaveCreator { discard: false });
                    }
                });
            });
        });
    });
    let top = Rect::from_min_size(
        screen.min + Vec2::splat(MARGIN),
        Vec2::new(lineup.width() / 2.0, 40.0),
    );
    ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
        slip::show(ui, |ui| {
            controls::check(
                ui,
                &mut creator.show_equipment,
                messages.look.show_equipment(),
            );
        });
    });
    if creator.discarding {
        let answer = dialog::modal(ui.ctx(), "discard character", DIALOG, |ui| {
            dialog::title(ui, words.discard_title());
            ui.label(TextRole::Body.rich(words.discard_body()).color(ink::INK2));
            ui.add_space(10.0);
            dialog::AnswerRow::new(words.discard(), words.keep_making())
                .danger(true)
                .show(ui)
        });
        match answer {
            Some(dialog::Answer::Confirm) => asked.push(Choice::LeaveCreator { discard: true }),
            Some(dialog::Answer::Cancel) => creator.discarding = false,
            None => {}
        }
    }
    asked
}

/// The question whether to carry on with the character the player left unfinished here.
fn offer(ui: &mut egui::Ui, content: &Content, creator: &mut Creator, draft: Draft, room: Rect) {
    let words = &messages::of(content).characters;
    ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(TextRole::NoteTitle.rich(words.carry_on_title()));
        ui.label(TextRole::Body.rich(words.carry_on_body()).color(ink::INK2));
        ui.horizontal(|ui| {
            if controls::primary(ui, words.carry_on()).clicked() {
                creator.carry_on(content, draft);
            }
            if controls::button(ui, words.start_over()).clicked() {
                creator.offered = None;
            }
        });
    });
}

/// The steps in a bar, each opening on a click.
fn step_bar(ui: &mut egui::Ui, content: &Content, creator: &mut Creator, room: Rect) {
    let words = &messages::of(content).characters;
    let mut steps = vec![
        (CreatorStep::Look, words.step_look()),
        (CreatorStep::Name, words.step_name()),
    ];
    if classes(content).len() > 1 {
        steps.insert(0, (CreatorStep::Class, words.step_class()));
    }
    let labels: Vec<&str> = steps.iter().map(|(_, label)| *label).collect();
    let open = steps
        .iter()
        .position(|(step, _)| *step == creator.step)
        .unwrap_or_default();
    let enabled = !creator.making();
    let clicked = ui
        .scope_builder(UiBuilder::new().max_rect(room), |ui| {
            ui::chip::steps(ui, Id::new("creator steps"), &labels, open, enabled)
        })
        .inner;
    if let Some((step, _)) = clicked.and_then(|index| steps.get(index)) {
        creator.open(*step);
    }
}

/// The classes as cards, each with its icon, name, description and starting items, and a line
/// under them saying the choice is for good.
fn class_step(
    ui: &mut egui::Ui,
    world: &mut World,
    content: &Content,
    creator: &mut Creator,
    pane: Rect,
) {
    let messages = messages::of(content);
    let words = &messages.characters;
    heading(ui, pane, words.choose_class());
    let mut y = pane.min.y + 40.0;
    for &class in classes(content) {
        let def = class.get(content);
        let card = Rect::from_min_size(
            Pos2::new(pane.min.x, y),
            Vec2::new(pane.width(), CLASS_CARD),
        );
        y += CLASS_CARD + 8.0;
        let selected = creator.class == class;
        let response =
            panel::choice_card(ui, card, Id::new(("class", class.index())), selected, false);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &def.name)
        });
        if response.clicked() {
            creator.choose_class(content, class);
        }
        if let Some(icon) = gui::image(world, &def.icon) {
            let at = Rect::from_min_size(card.min + Vec2::new(16.0, 16.0), Vec2::splat(48.0));
            ui.painter()
                .image(icon.texture, at, unit(), egui::Color32::WHITE);
        }
        if selected {
            pick::check_badge(
                ui.painter(),
                Pos2::new(card.max.x - 18.0, card.min.y + 18.0),
            );
        }
        let painter = ui.painter();
        painter.text(
            card.min + Vec2::new(80.0, 12.0),
            Align2::LEFT_TOP,
            &def.name,
            Face::BookMedium.id(19.0),
            ink::INK,
        );
        let flavour = painter.layout(
            def.flavour.to_string(),
            Face::Book.id(14.5),
            ink::INK2,
            card.width() - 110.0,
        );
        painter.galley(card.min + Vec2::new(80.0, 38.0), flavour, ink::INK2);
        if !def.starting_items.is_empty() {
            let items = messages.interface.listed(
                def.starting_items
                    .iter()
                    .map(|&item| SpanText::from(InlineItem::of(item)).into())
                    .collect(),
            );
            let line = words.starting_items(items);
            let room = Rect::from_min_max(
                card.min + Vec2::new(80.0, CLASS_CARD - 28.0),
                card.max - Vec2::new(16.0, 4.0),
            );
            ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
                inline::show_line(
                    ui,
                    world,
                    &line,
                    TextLook::role(TextRole::Small, ink::INK3),
                    None,
                );
            });
        }
    }
    let note = ui.painter().layout(
        words.class_for_good().to_owned(),
        TextRole::Small.font_id(),
        ink::INK3,
        pane.width(),
    );
    ui.painter()
        .galley(Pos2::new(pane.min.x, y + 4.0), note, ink::INK3);
}

/// The model editor, filling the pane, on the look the new character stands in.
fn look_step(
    ui: &mut egui::Ui,
    world: &mut World,
    content: &Content,
    creator: &mut Creator,
    keys: &CreatorKeys,
    pane: Rect,
) {
    let words = &messages::of(content).characters;
    let mut room = pane;
    if let Some(Trouble::Look(option)) = &creator.trouble {
        let refused = words.look_refused(option.as_str());
        let note = text_in(ui, pane, |ui| {
            sheet::label(ui, TextRole::Small, &refused, ink::RUBRIC)
        });
        room.min.y += note.height() + 8.0;
    }
    let Some(mut portraits) = world.remove_resource::<ActorPortraits>() else {
        return;
    };
    ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
        let cx = ModelEditorCx {
            content,
            pictures: &mut portraits,
            only: &[],
            randomize_key: keys.randomize.clone(),
            randomize_pressed: keys.randomize_pressed,
        };
        creator.editor.show(ui, cx, &mut creator.look);
        creator.editor.show_note(ui, room);
    });
    world.insert_resource(portraits);
}

/// The name field, what the name comes to under it on a line always kept for it, and the rules a
/// name follows. Says whether the player pressed the key that makes the character.
fn name_step(
    ui: &mut egui::Ui,
    world: &World,
    content: &Content,
    creator: &mut Creator,
    keys: &CreatorKeys,
    pane: Rect,
) -> bool {
    let messages = messages::of(content);
    let words = &messages.characters;
    heading(ui, pane, words.name_heading());
    let rules = &content.built::<GameSettings>().names;
    let field_room = Rect::from_min_size(
        Pos2::new(pane.min.x, pane.min.y + 48.0),
        Vec2::new(pane.width(), 34.0),
    );
    let before = creator.name.clone();
    let field = ui
        .scope_builder(UiBuilder::new().max_rect(field_room), |ui| {
            ui.add_enabled_ui(!creator.making(), |ui| {
                InputField::new(&mut creator.name)
                    .id(Id::new("character name"))
                    .hint(words.name_hint())
                    .width(field_room.width())
                    .char_limit(rules.max as usize * NAME_SLACK)
                    .return_key(keys.submit)
                    .show(ui)
            })
            .inner
        })
        .inner;
    if creator.focus_name {
        field.request_focus();
        creator.focus_name = false;
    }
    if creator.name != before {
        creator.typed(time::uptime(world));
    }
    let entered = field.lost_focus()
        && keys
            .submit
            .is_some_and(|submit| ui.input(|input| input.key_pressed(submit.logical_key)));
    let verdict = creator.verdict(content);
    let typed = names::trimmed(&creator.name).to_owned();
    let (said, color) = match verdict {
        Some(CharacterNameVerdict::Free) => (words.name_free().to_owned(), ink::VERDIGRIS),
        Some(CharacterNameVerdict::Taken) => (words.name_taken(typed.as_str()), ink::RUBRIC),
        Some(CharacterNameVerdict::NotAllowed) => {
            (words.name_not_allowed().to_owned(), ink::RUBRIC)
        }
        Some(CharacterNameVerdict::TooShort { min }) => (words.name_too_short(min), ink::RUBRIC),
        Some(CharacterNameVerdict::TooLong { max }) => (words.name_too_long(max), ink::RUBRIC),
        None if creator.checking(content) => (words.name_checking().to_owned(), ink::INK3),
        None => (String::new(), ink::INK3),
    };
    let line = Rect::from_min_max(
        Pos2::new(field_room.min.x, field_room.max.y + 10.0),
        pane.max,
    );
    text_in(ui, line, |ui| {
        let said = egui::RichText::new(said)
            .font(Face::Book.id(15.0))
            .color(color);
        ui.add(egui::Label::new(said).selectable(false))
    });
    let rules_room = Rect::from_min_max(
        Pos2::new(field_room.min.x, field_room.max.y + 44.0),
        pane.max,
    );
    let named_rules = words.name_rules(rules.min, rules.max);
    text_in(ui, rules_room, |ui| {
        sheet::label(ui, TextRole::Small, &named_rules, ink::INK3)
    });
    entered && creator.makeable(content)
}

/// Back and Next at the window's foot, Make character on the last step, and the way to send it
/// again when it never reached the server.
fn footing(
    ui: &mut egui::Ui,
    content: &Content,
    creator: &mut Creator,
    keys: &CreatorKeys,
    foot: Rect,
    asked: &mut Vec<Choice>,
) {
    let messages = messages::of(content);
    let words = &messages.characters;
    let first = if classes(content).len() > 1 {
        CreatorStep::Class
    } else {
        CreatorStep::Look
    };
    ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
        ui.horizontal_centered(|ui| {
            ui.add_enabled_ui(!creator.making(), |ui| {
                if creator.step != first
                    && controls::button(ui, messages.interface.back()).clicked()
                {
                    creator.open(match creator.step {
                        CreatorStep::Name => CreatorStep::Look,
                        CreatorStep::Look | CreatorStep::Class => CreatorStep::Class,
                    });
                }
            });
            if creator.trouble == Some(Trouble::Unreachable) {
                ui.label(TextRole::Small.rich(words.unreachable()).color(ink::RUBRIC));
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match creator.step {
                    CreatorStep::Name => {
                        let ready = creator.makeable(content);
                        let label = if creator.trouble == Some(Trouble::Unreachable) {
                            messages.screen.try_again()
                        } else {
                            words.make_character()
                        };
                        let key = keys.make.as_ref().filter(|_| ready);
                        if controls::call_to_action(ui, label, key, ready).clicked() {
                            asked.push(Choice::Make);
                        }
                        if creator.making() {
                            ui.spinner();
                        }
                    }
                    CreatorStep::Class | CreatorStep::Look => {
                        if controls::primary(ui, messages.interface.next()).clicked() {
                            creator.open(match creator.step {
                                CreatorStep::Class => CreatorStep::Look,
                                CreatorStep::Look | CreatorStep::Name => CreatorStep::Name,
                            });
                        }
                    }
                },
            );
        });
    });
}

fn heading(ui: &mut egui::Ui, pane: Rect, text: &str) {
    let room = Rect::from_min_max(pane.min + Vec2::new(0.0, 4.0), pane.max);
    text_in(ui, room, |ui| {
        sheet::label(ui, TextRole::NoteTitle, text, ink::INK)
    });
}

/// The label `add` lays, from the top left of `room` and wrapped at its width, so screen
/// readers name it as painted text never is: the room it takes.
fn text_in(
    ui: &mut egui::Ui,
    room: Rect,
    add: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> Rect {
    ui.scope_builder(UiBuilder::new().max_rect(room), add)
        .inner
        .rect
}

fn unit() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
}

/// How wide the creator's window is.
const PANE: f32 = 600.0;
const FOOT: f32 = 50.0;
const CLASS_CARD: f32 = 104.0;
const DIALOG: f32 = 420.0;

//! What the character select screen draws over the lineup: a label over each character and a
//! mark over each free place, the window listing every place, the chosen character's name with
//! the way into the world under it, and the buttons that sign out and close the game.

use bevy::prelude::*;
use ui::egui::emath::TSTransform;
use ui::egui::{self, Align2, Color32, Id, Pos2, Rect, Sense, Stroke, UiBuilder, Vec2};
use ui::face::{Face, TextRole};
use ui::keys::KeyCap;
use ui::sheet::{self, Sheet};
use ui::{controls, dusk, ink, paint, panel, slip};

use super::creator_window::{self, CreatorKeys};
use super::lineup::{self, PlaceOnScreen};
use super::{BOTTOM, Choice, Choosing, MARGIN, Roster, TURN_PER_POINT, now, playable};
use crate::core::content::Content;
use crate::core::gui::{self, Band, GuiImage};
use crate::core::time;
use crate::core::units::Radians;
use crate::systems::area::character_select::{self, CharacterPlaceIndex};
use crate::systems::input::map::{InputAction, InputMap};
use crate::systems::input::scope;
use crate::systems::messages;
use crate::systems::player::characters::CharacterCard;
use crate::systems::region::ShownPlace;

pub(super) fn draw(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let Some(choosing) = world.get_resource::<Choosing>() else {
        return;
    };
    if !choosing.revealed {
        return;
    }
    if choosing.creating.is_some() {
        creating(world, &gui);
        return;
    }
    let content = world.resource::<Content>().clone();
    let places = character_select::place_count(&content);
    let spots: Vec<Option<PlaceOnScreen>> = (0..places)
        .map(|place| lineup::on_screen(world, CharacterPlaceIndex(place)))
        .collect();
    let rows = rows(world, &content, places);
    let caps = Caps::of(world);
    let retry_in = world
        .resource::<Choosing>()
        .retry
        .due()
        .map(|due| due - time::uptime(world));
    let choosing = world.resource::<Choosing>();
    let mut drawn = Drawn::default();
    egui::Area::new(Id::new("character select"))
        .order(Band::Hud.order())
        .fixed_pos(Pos2::ZERO)
        .show(&gui, |ui| {
            let screen = ui.ctx().content_rect();
            ui.set_min_size(screen.size());
            let painter = ui.painter().clone();
            vignette(&painter, screen);
            let window = window_rect(screen, places);
            drawn.panel = Some(window);
            let lineup = Rect::from_min_max(
                screen.min,
                Pos2::new(window.min.x - GAP, screen.max.y - BOTTOM),
            );
            over_lineup(ui, choosing, &content, &spots, &rows, lineup, &mut drawn);
            list(ui, choosing, &content, &rows, window, retry_in, &mut drawn);
            chosen(ui, choosing, &content, &rows, &caps, screen, &mut drawn);
            buttons(ui, choosing, &content, &caps, screen, &mut drawn);
            if let Some(notice) = &choosing.notice {
                let at = Rect::from_center_size(
                    Pos2::new(lineup.center().x, screen.min.y + MARGIN + 20.0),
                    Vec2::new(lineup.width() * 0.6, 40.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
                    ui.vertical_centered(|ui| {
                        slip::show(ui, |ui| ui.label(notice));
                    });
                });
            }
        });
    if let Some(panel) = drawn.panel {
        world
            .resource_mut::<gui::WidgetRects>()
            .0
            .insert(super::PANEL.to_owned(), panel);
    }
    {
        let mut choosing = world.resource_mut::<Choosing>();
        choosing.pointed = drawn.pointed;
        if !drawn.choices.is_empty() {
            choosing.notice = None;
        }
    }
    let submit = world
        .resource::<InputMap>()
        .shortcut(InputAction::SubmitText);
    let mut choosing = world.resource_mut::<Choosing>();
    if let Some(choice) = choosing
        .deleting
        .as_mut()
        .and_then(|deleting| deleting.draw(&gui, &content, submit))
    {
        drawn.choices.push(choice);
    }
    for choice in drawn.choices {
        super::take(world, choice);
    }
}

/// Draws the creator in the place of the list, the creator held out of the world meanwhile for
/// the window to change it.
fn creating(world: &mut World, gui: &egui::Context) {
    let Some(mut creator) = world.resource_mut::<Choosing>().creating.take() else {
        return;
    };
    let keys = CreatorKeys::of(world, &creator);
    let mut choices = Vec::new();
    egui::Area::new(Id::new("character select"))
        .order(Band::Hud.order())
        .fixed_pos(Pos2::ZERO)
        .show(gui, |ui| {
            let screen = ui.ctx().content_rect();
            ui.set_min_size(screen.size());
            vignette(ui.painter(), screen);
            choices = creator_window::draw(ui, world, &mut creator, &keys, screen);
        });
    world.resource_mut::<Choosing>().creating = Some(creator);
    for choice in choices {
        super::take(world, choice);
    }
}

fn vignette(painter: &egui::Painter, screen: Rect) {
    let foot = Rect::from_min_max(Pos2::new(screen.min.x, screen.max.y - FADE), screen.max);
    painter.add(paint::fade_up(foot, Color32::from_black_alpha(120)));
}

/// What the screen's drawing made of the player's input: the place the pointer is on, and what
/// they chose.
#[derive(Default)]
struct Drawn {
    pointed: Option<CharacterPlaceIndex>,
    choices: Vec<Choice>,
    panel: Option<Rect>,
}

/// One place as the list and the labels show it: free, or the character holding it.
struct Row {
    place: CharacterPlaceIndex,
    held: Option<Held>,
}

struct Held {
    card: CharacterCard,
    /// Its level, class and place, for a character the build reads.
    summary: Option<String>,
    /// Where it stands, for a character the build reads.
    place: Option<ShownPlace>,
    level: Option<u32>,
    /// When it was last played, or how much longer it stays in a world.
    when: String,
    lingering: bool,
    icon: Option<GuiImage>,
}

/// The keys the screen names, each only while pressing it does what its hint says.
struct Caps {
    enter: Option<KeyCap>,
    back: Option<KeyCap>,
}

impl Caps {
    fn of(world: &World) -> Caps {
        let keys = world.resource::<InputMap>();
        let cap = |action| {
            scope::reads(world, action)
                .then(|| keys.cap(action))
                .flatten()
        };
        Caps {
            enter: cap(InputAction::PickChoice),
            back: cap(InputAction::Dismiss),
        }
    }
}

fn rows(world: &mut World, content: &Content, places: u32) -> Vec<Row> {
    let words = &messages::of(content);
    let now = now();
    let cards: Vec<CharacterCard> = world
        .resource::<Choosing>()
        .known()
        .map(|roster| roster.characters.clone())
        .unwrap_or_default();
    (0..places)
        .map(CharacterPlaceIndex)
        .map(|place| {
            let held = cards.iter().find(|card| card.place == place).map(|card| {
                let leaves = card.lingers_until.filter(|leaves| *leaves > now);
                let when = match leaves {
                    Some(leaves) => words
                        .characters
                        .lingering(words.time.countdown(leaves.since(now))),
                    None => words
                        .characters
                        .played(words.time.since(now.since(card.last_played))),
                };
                let class = card.sheet.as_ref().map(|sheet| sheet.class.get(content));
                Held {
                    summary: card.sheet.as_ref().map(|sheet| {
                        words.characters.summary(
                            sheet.level,
                            class.map_or("", |class| class.name.as_str()),
                            sheet.whereabouts.label(content),
                        )
                    }),
                    place: card
                        .sheet
                        .as_ref()
                        .map(|sheet| sheet.whereabouts.shown(content)),
                    level: card.sheet.as_ref().map(|sheet| sheet.level),
                    when,
                    lingering: leaves.is_some(),
                    icon: class.and_then(|class| gui::image(world, &class.icon)),
                    card: card.clone(),
                }
            });
            Row { place, held }
        })
        .collect()
}

/// The labels over the characters and the marks over the free places, while the camera
/// overlooks them all; and what picks a place, or turns the chosen character while the camera is
/// close on it.
fn over_lineup(
    ui: &mut egui::Ui,
    choosing: &Choosing,
    content: &Content,
    spots: &[Option<PlaceOnScreen>],
    rows: &[Row],
    room: Rect,
    drawn: &mut Drawn,
) {
    let words = &messages::of(content).characters;
    let painter = ui.painter().clone();
    if choosing.close && choosing.chosen_character().is_some() {
        let turn = ui.interact(room, Id::new("turn character"), Sense::drag());
        if turn.dragged() {
            drawn
                .choices
                .push(Choice::Turn(Radians(turn.drag_delta().x * TURN_PER_POINT)));
        }
        if let Some(spot) = choosing.chosen.and_then(|place| spots[place.0 as usize]) {
            let at = Pos2::new(spot.feet.x, spot.feet.y + 24.0);
            lettered(
                &painter,
                at,
                words.drag_to_turn(),
                TextRole::Small.font_id(),
                ink::CREAM,
                Align2::CENTER_TOP,
            );
        }
        return;
    }
    if choosing.known().is_none() {
        return;
    }
    for (row, spot) in rows.iter().zip(spots) {
        let Some(spot) = spot else {
            continue;
        };
        let body = egui_rect(spot.body).expand(PICK_SLACK).intersect(room);
        let feet = egui::pos2(spot.feet.x, spot.feet.y);
        let pick = body.union(Rect::from_center_size(
            feet,
            Vec2::new(GLYPH_PICK, GLYPH_PICK * 0.5),
        ));
        let response = ui.interact(
            pick.intersect(room),
            Id::new(("place", row.place.0)),
            Sense::click(),
        );
        let lit = response.hovered() || choosing.chosen == Some(row.place);
        if response.hovered() {
            drawn.pointed = Some(row.place);
        }
        if response.clicked() {
            drawn.choices.push(match row.held {
                Some(_) => Choice::Choose(row.place),
                None => Choice::Create(row.place),
            });
        }
        let top = egui::pos2(spot.top.x, spot.top.y - LABEL_LIFT);
        match &row.held {
            Some(held) => {
                let name_ink = if lit { ink::HONEY } else { ink::CREAM };
                let below = match held.level {
                    Some(level) => words.level(level),
                    None => words.unreadable().to_owned(),
                };
                lettered(
                    &painter,
                    top,
                    &below,
                    Face::Book.id(13.0),
                    name_ink.gamma_multiply(0.8),
                    Align2::CENTER_BOTTOM,
                );
                let name_at = top - Vec2::new(0.0, 15.0);
                let size = if lit { 19.0 } else { 17.0 };
                lettered(
                    &painter,
                    name_at,
                    &held.card.name,
                    Face::BookMedium.id(size),
                    name_ink,
                    Align2::CENTER_BOTTOM,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &held.card.name)
                });
            }
            None => {
                let middle = feet.y + (top.y - feet.y) * MARK_HEIGHT;
                let at = egui::pos2(feet.x, middle);
                let pointed = response.hovered();
                let color = if pointed {
                    ink::HONEY
                } else {
                    ink::CREAM.gamma_multiply(0.55)
                };
                painter.circle(
                    at,
                    15.0,
                    Color32::from_black_alpha(if pointed { 120 } else { 70 }),
                    Stroke::new(1.5, color),
                );
                ui::glyph::Mark::Plus.paint(
                    &painter,
                    Rect::from_center_size(at, Vec2::splat(12.0)),
                    color,
                );
                if pointed {
                    lettered(
                        &painter,
                        at - Vec2::new(0.0, 22.0),
                        words.new_character(),
                        Face::BookMedium.id(16.0),
                        ink::HONEY,
                        Align2::CENTER_BOTTOM,
                    );
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words.new_character())
                });
            }
        }
    }
}

/// The window listing every place: a card for each character, and one for each free place.
fn list(
    ui: &mut egui::Ui,
    choosing: &Choosing,
    content: &Content,
    rows: &[Row],
    window: Rect,
    retry_in: Option<crate::core::units::Seconds>,
    drawn: &mut Drawn,
) {
    let messages = messages::of(content);
    let words = &messages.characters;
    let painter = ui.painter().clone();
    let sheet = Sheet {
        title: Some(words.title()),
        closable: false,
        curl: false,
        depth: sheet::Depth::Front,
    };
    let body = sheet.paint(&painter, window).body;
    let used = rows.iter().filter(|row| row.held.is_some()).count();
    if let Roster::Unreachable(_) = &choosing.roster {
        let room = body.shrink(16.0);
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(TextRole::NoteTitle.rich(messages.screen.records_unreachable()));
                ui.label(messages.screen.records_safe());
                if let Some(left) = retry_in.filter(|left| left.0 > 0.0) {
                    let time = messages.time.countdown(left);
                    ui.label(
                        TextRole::Small
                            .rich(messages.screen.retrying_in(time))
                            .color(ink::INK3),
                    );
                }
                if controls::primary(ui, messages.screen.try_again()).clicked() {
                    drawn.choices.push(Choice::AskAgain);
                }
            });
        });
        return;
    }
    if choosing.known().is_some() {
        painter.text(
            Pos2::new(body.max.x - 14.0, body.min.y - 22.0),
            Align2::RIGHT_CENTER,
            words.count(used as u32, rows.len() as u32),
            TextRole::Small.font_id(),
            ink::INK3,
        );
    }
    let full = choosing.known().is_some() && used == rows.len();
    let foot_height = if full { FOOT + FULL_LINE } else { FOOT };
    let cards = Rect::from_min_max(
        body.min + Vec2::new(10.0, 8.0),
        Pos2::new(body.max.x - 10.0, body.max.y - foot_height),
    );
    ui.scope_builder(UiBuilder::new().max_rect(cards), |ui| {
        egui::ScrollArea::vertical()
            .id_salt("character cards")
            .auto_shrink(false)
            .show(ui, |ui| {
                for row in rows {
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), CARD), Sense::hover());
                    ui.add_space(CARD_GAP);
                    card(ui, choosing, content, row, rect, drawn);
                }
            });
    });
    if full {
        let at = Pos2::new(body.center().x, body.max.y - FOOT - FULL_LINE / 2.0);
        painter.text(
            at,
            Align2::CENTER_CENTER,
            words.full(rows.len() as u32),
            TextRole::Small.font_id(),
            ink::INK3,
        );
    }
    painter.hline(body.x_range(), body.max.y - FOOT, sheet::rule_stroke());
    let Some(held) = choosing.chosen_character() else {
        return;
    };
    let foot = Rect::from_min_max(Pos2::new(body.min.x, body.max.y - FOOT), body.max);
    let lingering = held.lingers_until.is_some_and(|leaves| leaves > now());
    ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
        ui.centered_and_justified(|ui| {
            let delete = controls::button_if(ui, !lingering, words.delete(held.name.as_str()))
                .on_disabled_hover_text(words.delete_in_world());
            if delete.clicked() {
                drawn.choices.push(Choice::Delete);
            }
        });
    });
}

fn card(
    ui: &mut egui::Ui,
    choosing: &Choosing,
    content: &Content,
    row: &Row,
    rect: Rect,
    drawn: &mut Drawn,
) {
    let words = &messages::of(content).characters;
    let id = Id::new(("character card", row.place.0));
    let lit = choosing.pointed == Some(row.place);
    if choosing.known().is_none() {
        ui.painter().rect_filled(rect, 6.0, ink::ink_wash(0.06));
        return;
    }
    let Some(held) = &row.held else {
        let response = panel::open_card(ui, rect, id, words.new_character(), lit);
        if response.hovered() {
            drawn.pointed = Some(row.place);
        }
        if response.clicked() {
            drawn.choices.push(Choice::Create(row.place));
        }
        return;
    };
    let selected = choosing.chosen == Some(row.place);
    let response = panel::choice_card(ui, rect, id, selected, lit);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &held.card.name)
    });
    if response.hovered() {
        drawn.pointed = Some(row.place);
    }
    if response.clicked() {
        drawn.choices.push(Choice::Choose(row.place));
    }
    let painter = ui.painter();
    painter.text(
        rect.min + Vec2::new(16.0, 10.0),
        Align2::LEFT_TOP,
        &held.card.name,
        Face::BookMedium.id(18.0),
        ink::INK,
    );
    let summary = held.summary.as_deref().unwrap_or(words.unreadable());
    painter.text(
        rect.min + Vec2::new(16.0, 34.0),
        Align2::LEFT_TOP,
        summary,
        Face::Book.id(13.5),
        ink::INK2,
    );
    let when_ink = if held.lingering {
        ink::OCHRE
    } else {
        ink::INK3
    };
    painter.text(
        rect.min + Vec2::new(16.0, 52.0),
        Align2::LEFT_TOP,
        &held.when,
        TextRole::Small.font_id(),
        when_ink,
    );
    if let Some(icon) = &held.icon {
        let at = Rect::from_center_size(
            Pos2::new(rect.max.x - 28.0, rect.center().y),
            Vec2::splat(ICON),
        );
        painter.image(
            icon.texture,
            at,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

/// The chosen character's name and what it is, at the foot of the screen, with the way into the
/// world under them.
fn chosen(
    ui: &mut egui::Ui,
    choosing: &Choosing,
    content: &Content,
    rows: &[Row],
    caps: &Caps,
    screen: Rect,
    drawn: &mut Drawn,
) {
    let words = &messages::of(content).characters;
    let Some(held) = choosing
        .chosen
        .and_then(|place| rows.get(place.0 as usize))
        .and_then(|row| row.held.as_ref())
    else {
        return;
    };
    let painter = ui.painter().clone();
    let middle = screen.center().x;
    lettered(
        &painter,
        Pos2::new(middle, screen.max.y - 116.0),
        &held.card.name,
        Face::BookMedium.id(34.0),
        ink::CREAM,
        Align2::CENTER_BOTTOM,
    );
    let Some(summary) = &held.summary else {
        lettered(
            &painter,
            Pos2::new(middle, screen.max.y - 98.0),
            words.unreadable_why(),
            Face::Book.id(16.0),
            ink::HONEY,
            Align2::CENTER_CENTER,
        );
        return;
    };
    let summary = lettered(
        &painter,
        Pos2::new(middle, screen.max.y - 98.0),
        summary,
        Face::Book.id(16.0),
        ink::HONEY,
        Align2::CENTER_CENTER,
    );
    if let Some(place) = &held.place {
        place.trail_on(ui.interact(summary, ui.id().with("chosen place"), Sense::hover()));
    }
    let now = now();
    let waits = choosing.lingering_besides(&held.card.id, now);
    let enabled = playable(choosing, now).is_some();
    let key = caps.enter.as_ref().filter(|_| enabled);
    let room = Rect::from_center_size(
        Pos2::new(middle, screen.max.y - 50.0),
        Vec2::new(320.0, 44.0),
    );
    ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
        ui.vertical_centered(|ui| {
            if controls::call_to_action(ui, words.enter_world(), key, enabled).clicked() {
                drawn.choices.push(Choice::Enter(held.card.id.clone()));
            }
        });
    });
    if let Some((other, leaves)) = waits {
        let time = messages::of(content).time.countdown(leaves.since(now));
        lettered(
            &painter,
            Pos2::new(middle, screen.max.y - 18.0),
            &words.waits_for(other.name.as_str(), time),
            TextRole::Small.font_id(),
            ink::CREAM,
            Align2::CENTER_CENTER,
        );
    }
}

/// Sign out and Quit at the foot of the screen, on a slip of their own, and while the camera is
/// close on a character, the key that steps back to them all.
fn buttons(
    ui: &mut egui::Ui,
    choosing: &Choosing,
    content: &Content,
    caps: &Caps,
    screen: Rect,
    drawn: &mut Drawn,
) {
    let words = &messages::of(content).characters;
    let corner = Pos2::new(screen.min.x + MARGIN, screen.max.y - MARGIN);
    let room = Rect::from_min_max(
        Pos2::new(corner.x, corner.y - 60.0),
        Pos2::new(screen.center().x - 180.0, corner.y),
    );
    ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Max), |ui| {
            slip::show(ui, |ui| {
                ui.horizontal(|ui| {
                    if controls::button(ui, words.sign_out()).clicked() {
                        drawn.choices.push(Choice::SignOut);
                    }
                    if controls::button(ui, words.quit()).clicked() {
                        drawn.choices.push(Choice::Quit);
                    }
                    if choosing.close
                        && let Some(back) = &caps.back
                    {
                        ui.add_space(6.0);
                        controls::key_hint_text(ui, back, words.all_characters());
                    }
                });
            });
        });
    });
}

/// The window's room at the right of the screen, as tall as its places need and no taller than
/// the screen leaves it.
fn window_rect(screen: Rect, places: u32) -> Rect {
    let cards = places as f32 * (CARD + CARD_GAP) + 8.0;
    let body = Vec2::new(LIST - 2.0 * sheet::CROSS_MARGIN, cards + FOOT + FULL_LINE);
    let outer = sheet::titled_size(body);
    let height = outer.y.min(screen.height() - MARGIN - BOTTOM);
    Rect::from_min_size(
        Pos2::new(screen.max.x - LIST - MARGIN, screen.min.y + MARGIN),
        Vec2::new(LIST, height),
    )
}

/// `text` set straight over the scene, edged dark all round so it reads over the brightest ground
/// the scene puts behind it, and outlined where it is set large.
fn lettered(
    painter: &egui::Painter,
    at: Pos2,
    text: &str,
    font: egui::FontId,
    color: Color32,
    align: Align2,
) -> Rect {
    let size = font.size;
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let rect = align.anchor_size(at, galley.size());
    let under = if size >= OUTLINED_FROM {
        dusk::reaching(dusk::OUTLINED, dusk::outline_reach(size))
    } else {
        dusk::EDGED.to_vec()
    };
    dusk::lettering(painter, rect.min, galley, &under, TSTransform::IDENTITY);
    rect
}

fn egui_rect(rect: bevy::math::Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.min.x, rect.min.y),
        Pos2::new(rect.max.x, rect.max.y),
    )
}

/// How wide the window of characters is.
const LIST: f32 = 318.0;
/// How tall letters set over the scene stand before they are outlined rather than edged.
const OUTLINED_FROM: f32 = 20.0;

const GAP: f32 = 10.0;
const FADE: f32 = 200.0;
const CARD: f32 = 70.0;
const CARD_GAP: f32 = 6.0;
const ICON: f32 = 34.0;
const FOOT: f32 = 46.0;
const FULL_LINE: f32 = 22.0;
/// How far past a body the pointer still picks it, and how wide the ground round a place is that
/// picks it.
const PICK_SLACK: f32 = 6.0;
const GLYPH_PICK: f32 = 90.0;
/// How far over the top of a body its label hangs.
const LABEL_LIFT: f32 = 8.0;
/// How high up a body standing at a free place its mark hangs, of the body's height.
const MARK_HEIGHT: f32 = 0.6;

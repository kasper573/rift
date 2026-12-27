use bevy::prelude::*;
use ui::controls::{self, Pill};
use ui::egui;
use ui::egui::load::SizedTexture;
use ui::egui::{
    Align, Align2, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use ui::face::{self, TextRole};
use ui::{float, ink, paint};

use super::{StatusCategory, StatusEffectDef, StatusEffectId, StatusInstance, Statuses, traits};
use crate::core::content::Content;
use crate::core::gui::{self, ImageSource};
use crate::core::script::OwnerRow;
use crate::core::text::{self, LineText, TextLook};
use crate::core::time::{self, UnixMillis};
use crate::systems::actor::plate;
use crate::systems::hud;
use crate::systems::messages::{self, Messages};
use crate::systems::notification::pop;
use crate::systems::player::session;
use crate::systems::{shield, stat};

const ICON: f32 = 24.0;
const GAP: f32 = 5.0;
const RING: f32 = 2.0;
/// The most statuses listed of someone else before the rest are counted.
const MOST_LISTED: usize = 6;
/// How far apart the chips of a strip stand, beside their height.
const CHIP_GAP: f32 = 0.2;
const CHIP_PAD: f32 = 0.15;
const CHIP_TEXT: f32 = 0.7;

pub fn row(ui: &mut Ui, world: &mut World, width: f32, first_row: Align) {
    let Some(me) = session::my_character(world) else {
        return;
    };
    let statuses = me.get::<Statuses>().cloned().unwrap_or_default();
    let shields = shield::held(world, me.id());
    if statuses.0.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    let now = time::server_now(world);
    let pitch = ICON + GAP;
    let across = (((width + GAP) / pitch).floor() as usize).max(1);
    let columns = statuses.0.len().min(across);
    let rows = statuses.0.len().div_ceil(across);
    let size = Vec2::new(columns as f32, rows as f32) * pitch - Vec2::splat(GAP);
    let (taken, _) = ui.allocate_exact_size(size, Sense::hover());
    for (index, status) in statuses.0.iter().enumerate() {
        let def = status.effect.get(&content);
        let (column, row) = ((index % across) as f32, (index / across) as f32);
        let top = match first_row {
            Align::Max => taken.max.y - ICON - row * pitch,
            Align::Min | Align::Center => taken.min.y + row * pitch,
        };
        let rect = Rect::from_min_size(
            Pos2::new(taken.max.x - ICON - column * pitch, top),
            Vec2::splat(ICON),
        );
        let response = ui.interact(rect, ui.id().with(("status", index)), Sense::hover());
        icon(ui, world, rect, def, false);
        name(&response, &content, def);
        let shield_left = shields
            .iter()
            .find(|shield| shield.status == status.effect)
            .map(|shield| shield.left);
        tooltip(&response, world, status, now, shield_left);
    }
}

/// The statuses someone else carries, as their plate and their row of the party list them: those
/// that hinder before those that help, the soonest to end first, the ones past the sixth
/// counted, and after them the ones a ward has just kept off.
pub struct StatusStrip {
    listed: Vec<StatusInstance>,
    more: Vec<StatusInstance>,
    kept_off: Vec<StatusEffectId>,
    viewer: Option<Entity>,
    now: Option<UnixMillis>,
    side: f32,
}

impl StatusStrip {
    /// The strip of `carrier`, its icons `side` tall, or none when there is nothing to list.
    pub fn of(world: &World, carrier: Entity, side: f32) -> Option<StatusStrip> {
        let content = world.resource::<Content>();
        let viewer = session::me(world);
        let mut listed = world
            .get::<Statuses>(carrier)
            .map(|statuses| statuses.0.clone())
            .unwrap_or_default();
        let kept_off = pop::warded_off(world, carrier);
        if listed.is_empty() && kept_off.is_empty() {
            return None;
        }
        listed.sort_by_key(|status| {
            let helps = status.effect.get(content).category(content) == StatusCategory::Buff;
            (helps, status.until.map_or(u64::MAX, |until| until.0))
        });
        let more = listed.split_off(listed.len().min(MOST_LISTED));
        Some(StatusStrip {
            listed,
            more,
            kept_off,
            viewer,
            now: time::server_now(world),
            side,
        })
    }

    pub fn size(&self, gui: &egui::Context, messages: &Messages) -> Vec2 {
        let chips = self.chips(gui, messages);
        let gaps = chips.len().saturating_sub(1) as f32 * self.side * CHIP_GAP;
        Vec2::new(chips.iter().sum::<f32>() + gaps, self.side)
    }

    /// Draws the strip from `min` rightward, each chip telling of its status to the pointer.
    pub fn show(&self, ui: &mut Ui, world: &mut World, min: Pos2, id: egui::Id) {
        let content = world.resource::<Content>().clone();
        let messages = messages::of(&content);
        let widths = self.chips(ui.ctx(), messages);
        let font = self.font();
        let mut left = min.x;
        let mut chip = |ui: &mut Ui, index: usize| {
            let rect =
                Rect::from_min_size(Pos2::new(left, min.y), Vec2::new(widths[index], self.side));
            left += widths[index] + self.side * CHIP_GAP;
            let response = ui.interact(rect, id.with(index), Sense::hover());
            ui.painter().rect_filled(rect, self.side * 0.2, ink::FRAME);
            (rect, response)
        };
        let square = |rect: Rect| Rect::from_min_size(rect.min, Vec2::splat(self.side)).shrink(1.0);
        for (index, status) in self.listed.iter().enumerate() {
            let (rect, response) = chip(ui, index);
            let def = status.effect.get(&content);
            let mine = self.viewer.is_some() && status.by == self.viewer;
            icon(ui, world, square(rect), def, mine);
            if let Some(left) = self.left(messages, status) {
                let at = Pos2::new(rect.max.x - self.side * CHIP_PAD, rect.center().y);
                ui.painter()
                    .text(at, Align2::RIGHT_CENTER, left, font.clone(), Color32::WHITE);
            }
            name(&response, &content, def);
            tooltip(&response, world, status, self.now, None);
        }
        if !self.more.is_empty() {
            let (rect, response) = chip(ui, self.listed.len());
            let count = messages.status.more(self.more.len());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                &count,
                font.clone(),
                Color32::WHITE,
            );
            let rest: Vec<LineText> = self
                .more
                .iter()
                .map(|status| LineText::plain(status.effect.get(&content).name.clone()))
                .collect();
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, count.clone())
            });
            hud::tooltip_marked(&response, world, None, None, &rest, None);
        }
        let after = self.listed.len() + usize::from(!self.more.is_empty());
        for (index, status) in self.kept_off.iter().enumerate() {
            let (rect, response) = chip(ui, after + index);
            let def = status.get(&content);
            ui.scope(|ui| {
                ui.set_opacity(0.6);
                icon(ui, world, square(rect), def, false);
            });
            let stroke = Stroke::new((self.side * 0.12).max(1.5), DEBUFF);
            ui.painter()
                .line_segment([rect.left_bottom(), rect.right_top()], stroke);
            let said = messages.status.kept_off(&def.name);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone())
            });
            hud::tooltip_marked(&response, world, None, None, &[said.clone().into()], None);
        }
    }

    /// How wide each chip is, in the order they are drawn.
    fn chips(&self, gui: &egui::Context, messages: &Messages) -> Vec<f32> {
        let font = self.font();
        let words = |text: &str| paint::text_size(gui, text, font.clone()).x;
        let pad = self.side * CHIP_PAD;
        let timed = self.listed.iter().map(|status| {
            // A countdown under a minute takes the room its longest second does, so the strip
            // does not twitch as the seconds change width.
            let room = match status.until.zip(self.now) {
                Some((until, now)) if until.since(now).0 < 60.0 => Some(messages.time.seconds(59)),
                _ => self.left(messages, status),
            };
            self.side + room.map_or(0.0, |room| words(&room) + 2.0 * pad)
        });
        let more = (!self.more.is_empty())
            .then(|| words(&messages.status.more(self.more.len())) + 2.0 * pad);
        timed
            .chain(more)
            .chain(self.kept_off.iter().map(|_| self.side))
            .collect()
    }

    fn left(&self, messages: &Messages, status: &StatusInstance) -> Option<String> {
        let (until, now) = status.until.zip(self.now)?;
        Some(messages.time.rough(until.since(now)))
    }

    fn font(&self) -> FontId {
        face::Face::BookBold.id(self.side * CHIP_TEXT)
    }
}

/// The statuses the scripts of `row` may put on someone, each a pill that tells of its status to
/// the pointer, after the word for what they are.
pub fn applied(ui: &mut Ui, world: &mut World, row: OwnerRow) {
    let content = world.resource::<Content>().clone();
    for (pill, effect) in applied_pills(ui, world, &content, row) {
        let unheld = StatusInstance {
            effect,
            power: 1.0,
            since: UnixMillis(0),
            until: None,
            by: None,
        };
        told(&pill, world, &unheld, None);
    }
}

/// The pills of [`applied`], each with its status, for a reader who may be told of it.
pub fn applied_pills(
    ui: &mut Ui,
    images: &mut (impl ImageSource + ?Sized),
    content: &Content,
    row: OwnerRow,
) -> Vec<(Response, StatusEffectId)> {
    let applied = super::effects::applied_by(content, row);
    if applied.is_empty() {
        return Vec::new();
    }
    controls::worded_row(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let heading = messages::of(content).combat.applies_heading();
        ui.label(TextRole::CardBody.rich(heading).color(ink::INK2));
        applied
            .into_iter()
            .map(|status| {
                let def = status.get(content);
                let icon = images.image(&def.icon).map(|image| image.texture);
                let pill = controls::kind_pill(ui, icon, &def.name, Pill::Ink);
                (pill, status)
            })
            .collect()
    })
    .inner
}

/// A status as its icon in `rect`, ringed by its category. One the viewer put on someone else
/// is `mine`, and outlined.
pub fn icon(ui: &mut Ui, world: &mut World, rect: Rect, def: &StatusEffectDef, mine: bool) {
    let image = gui::image(world, &def.icon);
    let category = def.category(world.resource::<Content>());
    draw_icon(ui, image.map(|image| image.texture), rect, category, mine);
}

/// The status icon whose picture is `image`, as [`icon`] draws it.
pub fn draw_icon(
    ui: &mut Ui,
    image: Option<egui::TextureId>,
    rect: Rect,
    category: StatusCategory,
    mine: bool,
) {
    let ring_width = RING * rect.width() / ICON;
    let framed = rect.expand(ring_width);
    ui.painter().rect_filled(framed, 3.0, ink::FRAME);
    if let Some(image) = image {
        egui::Image::new(SizedTexture::new(image, rect.size())).paint_at(ui, rect);
    }
    ring(ui, framed, category, ring_width);
    if mine {
        let outline = Stroke::new(ring_width.max(1.0), Color32::WHITE);
        ui.painter()
            .rect_stroke(framed, 3.0, outline, StrokeKind::Outside);
    }
}

/// What a status says of itself to the pointer: its types, what it holds on its carrier, its
/// description, who put it there and how long it has left. On the player's own statuses, it also
/// says what is left of a shield it holds, `shield_left`.
pub fn tooltip(
    response: &Response,
    world: &mut World,
    status: &StatusInstance,
    now: Option<UnixMillis>,
    shield_left: Option<f32>,
) {
    let messages = messages::of(world.resource::<Content>());
    let carried = Carried {
        left: time_left(messages, status.until, now),
        shield_left,
    };
    told(response, world, status, Some(carried));
}

/// What a carried status's tooltip says beside what the status is: how long it has `left`, and
/// what is left of its shield where its carrier's player is the one told.
struct Carried {
    left: String,
    shield_left: Option<f32>,
}

/// The tooltip of a status, with what it is to its carrier when someone carries it.
fn told(response: &Response, world: &mut World, status: &StatusInstance, carried: Option<Carried>) {
    float::tooltip(response, |ui| {
        let content = world.resource::<Content>().clone();
        let messages = messages::of(&content);
        let def = status.effect.get(&content);
        ui.set_max_width(hud::TOOLTIP_WIDTH);
        ui.spacing_mut().item_spacing.y = 2.0;
        controls::worded_row(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            if let Some(image) = gui::image(world, &def.icon) {
                ui.add(image.widget(Vec2::splat(TextRole::Tooltip.size())));
            }
            ui.label(face::bold(def.name.as_str()).size(TextRole::Tooltip.size()));
            for (kind, icon) in def.marked_kinds(&content) {
                let icon = gui::image(world, icon).map(|image| image.texture);
                controls::kind_pill(ui, icon, &kind.name, Pill::Ink);
            }
        });
        let line = |ui: &mut Ui, line: &LineText, look: TextLook| {
            text::show(ui, world, &line.styled(&content), look, None);
        };
        for held in traits::lines(&content, OwnerRow::of_row(status.effect)) {
            line(ui, &held, TextLook::role(TextRole::Tooltip, ink::INK2));
        }
        let shield_left = carried.as_ref().and_then(|carried| carried.shield_left);
        if let Some(shield_left) = shield_left {
            let said = messages.combat.shield_left(stat::whole(shield_left));
            line(
                ui,
                &said.into(),
                TextLook::role(TextRole::Tooltip, ink::INK2),
            );
        }
        if !def.description.is_empty() {
            let look = TextLook::role(TextRole::Tooltip, ink::INK3);
            line(ui, &def.description.as_str().into(), look);
        }
        let from = status
            .by
            .and_then(|by| plate::label_of(world, &content, by)?.name)
            .map(|by| messages.status.from(by));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let look = TextLook::new(TextRole::Small.size(), ink::INK3);
            let left = carried.map(|carried| carried.left);
            for said in [from, left].into_iter().flatten() {
                text::show(
                    ui,
                    world,
                    &LineText::plain(said).styled(&content),
                    look,
                    None,
                );
            }
        });
    });
}

fn name(response: &Response, content: &Content, def: &StatusEffectDef) {
    let messages = messages::of(content);
    let category = def.category(content).named(&messages.status);
    let label = messages.status.named(category, &def.name);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label.clone()));
}

/// How long something that ends `until`, or never, lasts from `now`, as a status's tooltip says it.
pub fn time_left(
    messages: &Messages,
    until: Option<UnixMillis>,
    now: Option<UnixMillis>,
) -> String {
    match (until, now) {
        (Some(until), Some(now)) => messages.time.left(messages.time.rough(until.since(now))),
        (Some(_), None) => messages.time.ending().to_owned(),
        (None, _) => messages.status.until_removed().to_owned(),
    }
}

// The ring's pattern says the category as well as its colour does.
fn ring(ui: &Ui, rect: Rect, category: StatusCategory, width: f32) {
    match category {
        StatusCategory::Buff => {
            ui.painter()
                .rect_stroke(rect, 3.0, Stroke::new(width, BUFF), StrokeKind::Inside);
        }
        StatusCategory::Debuff => {
            let dash = 5.0 * width / RING;
            paint::dashed_rect(
                ui.painter(),
                rect,
                Stroke::new(width, DEBUFF),
                dash,
                dash * 0.6,
            );
        }
    }
}

const BUFF: Color32 = Color32::from_rgb(0x6F, 0xC2, 0x86);
const DEBUFF: Color32 = Color32::from_rgb(0xE0, 0x6A, 0x5C);

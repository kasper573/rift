use bevy::prelude::*;
use ui::egui::{Align, Color32, Layout, Response, Sense, Stroke, Ui, Vec2};
use ui::face::TextRole;
use ui::glyph::{self, Mark};
use ui::{face, ink, sheet};

use crate::core::content::Content;
use crate::core::gui;
use crate::core::text::LineText;
use crate::core::time;
use crate::systems::GameSettings;
use crate::systems::actor::Name;
use crate::systems::combat::damage_type::{DamageTypeDef, DamageTypeId};
use crate::systems::hud;
use crate::systems::messages::Messages;
use crate::systems::player::session;
use crate::systems::stat::{BoostBy, StatKind, StatMessages};
use crate::systems::status::effects::{BoostsStat, Resists};
use crate::systems::status::traits::HeldBoost;
use crate::systems::status::traits::{self, HeldTrait};
use crate::systems::status::{Share, Trait, Traits};
use crate::systems::{class, messages, shield, stat};

const ROW_PADDING: f32 = 2.0;
const ICON: f32 = 14.0;
const SECTION_GAP: f32 = 12.0;
const BAR: Vec2 = Vec2::new(64.0, 5.0);

pub fn pane(ui: &mut Ui, world: &World) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = 0.0;
    let Some(me) = session::my_character(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let messages = messages::of(&content);
    let held = me.get::<Traits>().cloned().unwrap_or_default();
    for row in stat_rows(world, &content, &held) {
        ui.add_space(ROW_PADDING);
        let shown = ui
            .horizontal(|ui| {
                ui.label(face::body(row.label.as_str()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(face::bold(row.value.as_str()));
                });
            })
            .response;
        if let Some(does) = &row.does {
            ui.label(TextRole::Small.rich(does.as_str()).color(ink::INK3));
        }
        if !row.told.is_empty() {
            let over = ui.interact(shown.rect, shown.id.with(&row.label), Sense::hover());
            hud::tooltip(&over, world, &row.label, &row.told, None);
        }
        ui.add_space(ROW_PADDING);
        rule(ui);
    }
    resistances(ui, world, &content, messages, &held);
    wards(ui, world, &content, messages, &held);
}

struct StatRow {
    label: String,
    value: String,
    /// What the stat does for its holder now, under its row.
    does: Option<String>,
    /// What its tooltip tells of it, where it has more to tell.
    told: Vec<LineText>,
}

impl StatRow {
    fn plain(label: impl Into<String>, value: impl Into<String>) -> StatRow {
        StatRow {
            label: label.into(),
            value: value.into(),
            does: None,
            told: Vec::new(),
        }
    }
}

fn stat_rows(world: &World, content: &Content, held: &Traits) -> Vec<StatRow> {
    let Some(me) = session::my_character(world) else {
        return Vec::new();
    };
    let entity = me.id();
    let stats = stat::effective_all(world, entity);
    let class = class::of(world, entity)
        .map(|class| class.get(content).name.to_string())
        .unwrap_or_default();
    let name = me
        .get::<Name>()
        .map(|name| name.name.to_string())
        .unwrap_or_default();
    let messages = messages::of(content);
    let words = &messages.stat;
    let armor = &world.resource::<GameSettings>().armor;
    let level = words.figure(class::level(world, entity));
    [
        StatRow::plain(words.name(), name),
        StatRow::plain(words.class(), class),
        StatRow::plain(words.level(), level),
    ]
    .into_iter()
    .chain(stats.listed().map(|stat| {
        let mut row = StatRow::plain(stat.kind.named(words), shown(words, stat));
        let sources = || boosts_told(content, messages, held, stat.kind);
        let lowered = |lowers: bool| {
            let types = content.ids::<DamageTypeDef>();
            let named = types
                .map(|of| of.get(content))
                .filter(|of| of.armor == lowers)
                .map(|of| of.name.to_string());
            messages.interface.listed_words(named.collect())
        };
        match stat.kind {
            StatKind::Armor => {
                let stops = messages.combat.armor_stops(armor.stopped(stat.value, 0.0));
                row.told = sources()
                    .into_iter()
                    .chain([
                        stops.clone().into(),
                        lowered(true).into(),
                        messages.combat.armor_worth().into(),
                        messages.combat.armor_spares().into(),
                        lowered(false).into(),
                    ])
                    .collect();
                row.does = Some(stops);
            }
            StatKind::ArmorPenetration => {
                let ignores = messages.combat.armor_ignored(armor.ignored(stat.value));
                let kept = |penetration| 1.0 - armor.stopped(armor.half_at, penetration);
                let harder = kept(stat.value) / kept(0.0) - 1.0;
                row.told = sources()
                    .into_iter()
                    .chain([
                        ignores.clone().into(),
                        messages
                            .combat
                            .penetration_case(armor.half_at, harder)
                            .into(),
                        messages.combat.penetration_spares().into(),
                    ])
                    .collect();
                row.does = Some(ignores);
            }
            StatKind::Shield => {
                let held = shield::widget::shown(world, entity);
                let drawn = if held > 0.0 { stat::whole(held) } else { 0 };
                row.value = words.figure(drawn);
                let now = time::server_now(world);
                row.told = shield::widget::held_told(world, content, entity, now)
                    .into_iter()
                    .chain([
                        messages.combat.shield_before_health().into(),
                        messages.combat.shield_order().into(),
                    ])
                    .collect();
            }
            _ => {}
        }
        row
    }))
    .collect()
}

/// Where the boosts of a stat come from, a line a source.
fn boosts_told(
    content: &Content,
    messages: &Messages,
    held: &Traits,
    stat: StatKind,
) -> Vec<LineText> {
    held.0
        .iter()
        .filter_map(|held| match held.held {
            Trait::Boost(HeldBoost { boost, .. }) if boost.stat == stat => {
                let said = traits::boost_line(
                    messages,
                    BoostsStat {
                        stat,
                        amount: Some(boost.by.amount()),
                        share: matches!(boost.by, BoostBy::Share(_)),
                    },
                );
                Some(sourced(content, messages, held, said))
            }
            _ => None,
        })
        .collect()
}

fn sourced(content: &Content, messages: &Messages, held: &HeldTrait, said: String) -> LineText {
    let (source, _) = held.source.named(content);
    LineText::plain(messages.combat.sourced(said, &*source))
}

/// What the player's character holds against one damage type, or against all of them.
struct Resistance {
    damage: Option<DamageTypeId>,
    /// Every share held, added up.
    sum: f32,
    immune: bool,
    held: Vec<HeldTrait>,
}

fn resistances(ui: &mut Ui, world: &World, content: &Content, messages: &Messages, held: &Traits) {
    let words = &messages.combat;
    let settings = world.resource::<GameSettings>().resistance;
    let mut rows: Vec<Resistance> = Vec::new();
    for trait_held in &held.0 {
        let Trait::Resistance { damage, by, .. } = trait_held.held else {
            continue;
        };
        let at = rows.iter().position(|row| row.damage == damage);
        let at = at.unwrap_or_else(|| {
            rows.push(Resistance {
                damage,
                sum: 0.0,
                immune: false,
                held: Vec::new(),
            });
            rows.len() - 1
        });
        match by {
            Share::Immune => rows[at].immune = true,
            Share::Part(part) => rows[at].sum += part,
        }
        rows[at].held.push(trait_held.clone());
    }
    ui.add_space(SECTION_GAP);
    sheet::section(ui, words.resistances());
    if rows.is_empty() {
        ui.label(
            TextRole::Small
                .rich(words.no_resistances())
                .color(ink::INK3),
        );
        return;
    }
    rows.sort_by_key(|row| row.damage.map(|of| of.get(content).name.to_string()));
    for row in rows {
        let share = settings.clamped(row.sum);
        let (name, icon) = match row.damage {
            Some(of) => {
                let of = of.get(content);
                (of.name.as_str(), gui::kept_image(world, &of.icon.path()))
            }
            None => (words.all_damage(), None),
        };
        ui.add_space(ROW_PADDING);
        let shown = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                match icon {
                    Some(icon) => {
                        ui.add(icon.widget(Vec2::splat(ICON)));
                    }
                    None => {
                        ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
                    }
                }
                ui.label(face::body(name));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (said, mark, color) = match (row.immune, share < 0.0) {
                        (true, _) => (words.immune().to_owned(), None, ink::INK),
                        (false, true) => {
                            (words.weaker(-share), Some(Mark::CaretUp), ink::VERMILION)
                        }
                        (false, false) => (words.share(share), Some(Mark::CaretDown), ink::INK),
                    };
                    if !row.immune && row.sum > settings.cap {
                        ui.label(TextRole::Small.rich(words.capped()).color(ink::INK3));
                    }
                    ui.label(face::bold(said).color(color));
                    if let Some(mark) = mark {
                        glyph::show(ui, mark, 12.0, color);
                    }
                    let filled = if row.immune {
                        1.0
                    } else {
                        share.abs().clamp(0.0, 1.0)
                    };
                    bar(ui, filled, color);
                });
            })
            .response;
        let over = ui.interact(shown.rect, shown.id.with(("resists", name)), Sense::hover());
        resistance_told(&over, world, content, messages, &row, share);
        ui.add_space(ROW_PADDING);
        rule(ui);
    }
}

fn resistance_told(
    over: &Response,
    world: &World,
    content: &Content,
    messages: &Messages,
    row: &Resistance,
    share: f32,
) {
    let words = &messages.combat;
    let whole = Resists {
        damage: row.damage,
        by: Some(if row.immune {
            Share::Immune
        } else {
            Share::Part(share)
        }),
        conditional: false,
    };
    let title = traits::resist_line(content, messages, &whole).unwrap_or_default();
    let mut told: Vec<LineText> = Vec::new();
    for held in &row.held {
        let Trait::Resistance { damage, by, when } = held.held else {
            continue;
        };
        let one = Resists {
            damage,
            by: Some(by),
            conditional: when.is_some(),
        };
        if let Some(said) = traits::resist_line(content, messages, &one) {
            told.push(sourced(content, messages, held, said));
        }
        if when.is_some() {
            told.push(words.at_times().into());
        }
    }
    let settings = world.resource::<GameSettings>().resistance;
    if !row.immune && row.sum > settings.cap {
        told.push(words.uncapped(row.sum).into());
    }
    hud::tooltip(over, world, &title, &told, None);
}

fn wards(ui: &mut Ui, world: &World, content: &Content, messages: &Messages, held: &Traits) {
    let warded: Vec<&HeldTrait> = held
        .0
        .iter()
        .filter(|held| matches!(held.held, Trait::Ward(_)))
        .collect();
    if warded.is_empty() {
        return;
    }
    ui.add_space(SECTION_GAP);
    sheet::section(ui, messages.combat.wards());
    for held in warded {
        let Trait::Ward(ward) = &held.held else {
            continue;
        };
        let (source, icon) = held.source.named(content);
        let icon = icon.and_then(|icon| gui::kept_image(world, &icon.path()));
        for said in traits::ward_lines(content, messages, &ward.statuses) {
            ui.add_space(ROW_PADDING);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(face::body(said));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(TextRole::Small.rich(&*source).color(ink::INK3));
                    if let Some(icon) = &icon {
                        ui.add(icon.widget(Vec2::splat(ICON)));
                    }
                });
            });
            ui.add_space(ROW_PADDING);
            rule(ui);
        }
    }
}

fn bar(ui: &mut Ui, filled: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(BAR, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, BAR.y / 2.0, ink::ink_wash(0.12));
    let mut full = rect;
    full.set_width(rect.width() * filled);
    painter.rect_filled(full, BAR.y / 2.0, color);
}

fn rule(ui: &mut Ui) {
    let line = ui.cursor().min.y;
    ui.painter().hline(
        ui.max_rect().x_range(),
        line,
        Stroke::new(1.0, ink::ink_wash(0.12)),
    );
}

fn shown(words: &StatMessages, stat: stat::Stat) -> String {
    match stat.kind.unit() {
        Some(unit) => words.figure_with_unit(unit, stat.value),
        None => words.figure(stat.value),
    }
}

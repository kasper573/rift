use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use strum::VariantArray;
use ui::card::{self, Card, CardResponse, CardTilt};
use ui::controls::{self, Pill};
use ui::egui;
use ui::egui::{Rect, Response, Ui};
use ui::face::{self, TextRole};
use ui::float;
use ui::glyph::CardKind;
use ui::ink;

use super::{Rank, SkillDef, SkillId, SkillMessages, SkillStat};
use crate::core::card::{self as finish, CardStyleDef, CardWearer};
use crate::core::content::Content;
use crate::core::geometry::Shape;
use crate::core::gui::{self, Band};
use crate::core::stage::card::HungCardLamp;
use crate::core::text::{self, StyledLine, TextLook};
use crate::systems::chat::ChatEmbed;
use crate::systems::class::{self, ClassId, NodeKey};
use crate::systems::messages::{self, Direction, Messages};

use crate::core::script::{OwnerRow, condition};
use crate::core::text::LineText;
use crate::systems::combat;
use crate::systems::equipment::category;
use crate::systems::equipment::{self, Equipment};
use crate::systems::hud::{self, WindowKey};
use crate::systems::item::card::{self as item_card, CardLook};
use crate::systems::item::{Inventory, ItemId, ItemStack};
use crate::systems::mention::Mention;
use crate::systems::player::session;
use crate::systems::requirement;
use crate::systems::screen::ClientScreen;
use crate::systems::skill::Learned;
use crate::systems::stat::{self, Vital};
use crate::systems::status;
use crate::systems::terminal::chat;

/// One skill as the player sees it: the row at the rank they hold, with the node that unlocks it
/// when it sits in their tree, and the worn item that grants it when that is how they know it.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillCard {
    pub skill: SkillId,
    pub rank: Rank,
    pub node: Option<NodeAccess>,
    pub granted_by: Option<ItemId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeAccess {
    pub class: ClassId,
    pub node: NodeKey,
}

pub struct SkillCardPlugin;

impl Plugin for SkillCardPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<hud::Pinned<SkillId>>()
            .add_systems(
                Update,
                hud::raise_pinned::<SkillId>(WindowKey::SkillCard)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(
                EguiPrimaryContextPass,
                draw_card
                    .in_set(Band::Hud)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), hud::forget_pinned::<SkillId>);
    }
}

pub fn open(world: &mut World, skill: SkillId, from: Option<Rect>) {
    hud::pin(world, skill, from);
}

/// How far the pinned card is turned toward the pointer.
pub fn tilt(world: &World) -> CardTilt {
    hud::pinned_tilt(world, WindowKey::SkillCard)
}

/// The lamp the pinned card is lit by, while it is on the stage.
pub fn lamp(world: &World) -> Option<HungCardLamp> {
    hud::pinned_lamp(world, WindowKey::SkillCard)
}

pub fn shown(world: &World) -> Option<SkillId> {
    hud::pinned::<SkillId>(world)
}

pub fn close(world: &mut World) -> bool {
    hud::unpin::<SkillId>(world)
}

pub fn showing(world: &World) -> bool {
    hud::pinned::<SkillId>(world).is_some()
}

pub fn layer() -> egui::LayerId {
    hud::window_layer(WindowKey::SkillCard)
}

/// The card of a skill as the player's own character knows it.
pub fn of(world: &World, skill: SkillId) -> SkillCard {
    let content = world.resource::<Content>();
    let me = session::me(world);
    let rank = me.map_or(Rank::NONE, |me| super::rank_of(world, me, skill));
    let node = me.and_then(|me| class::of(world, me)).and_then(|class| {
        class
            .get(content)
            .tree
            .node_of(skill)
            .map(|node| NodeAccess {
                class,
                node: node.key.clone(),
            })
    });
    let learned = me
        .zip(node.as_ref())
        .and_then(|(me, access)| Some(world.get::<Learned>(me)?.rank(&access.node)))
        .unwrap_or(Rank::NONE);
    let granted_by = (rank > learned)
        .then(|| {
            me.and_then(|me| world.get::<Equipment>(me))?
                .slots
                .values()
                .copied()
                .find(|item| super::grants_of(content, *item).contains(&skill))
        })
        .flatten();
    SkillCard {
        skill,
        rank,
        node,
        granted_by,
    }
}

pub fn tooltip(
    response: &Response,
    world: &mut World,
    card: &SkillCard,
    hint: Option<&StyledLine>,
) {
    float::tooltip(response, |ui| {
        let content = world.resource::<Content>().clone();
        let def = card.skill.get(&content);
        let line = overview(world, &content, def, card);
        ui.set_max_width(hud::TOOLTIP_WIDTH);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.label(face::bold(def.name.as_str()).size(TextRole::Tooltip.size()));
            let aside = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(aside, |ui| type_pills(ui, world, &content, def));
        });
        text::show(
            ui,
            world,
            &line.styled(&content),
            TextLook::role(TextRole::Tooltip, ink::INK2),
            None,
        );
        let applies = status::effects::applied_by(&content, OwnerRow::of_row(card.skill));
        let applies = (!applies.is_empty()).then(|| {
            let named = applies
                .iter()
                .map(|status| status.get(&content).name.clone());
            let listed = messages::of(&content)
                .interface
                .listed_words(named.collect());
            messages::of(&content).combat.applies(listed)
        });
        for said in deals(world, &content, card.skill)
            .into_iter()
            .chain(applies)
        {
            let look = TextLook::role(TextRole::Tooltip, ink::INK2);
            text::show(
                ui,
                world,
                &LineText::plain(said).styled(&content),
                look,
                None,
            );
        }
        if let Some(hint) = hint {
            let look = TextLook::new(TextRole::Small.size(), ink::INK3);
            text::show(ui, world, hint, look, None);
        }
    });
}

pub fn kind(content: &Content, skill: SkillId) -> CardKind {
    if skill.is_passive(content) {
        CardKind::Passive
    } else {
        CardKind::Active
    }
}

pub fn show(ui: &mut Ui, world: &mut World, card: &SkillCard, look: CardLook) -> CardResponse {
    let content = world.resource::<Content>().clone();
    let def = card.skill.get(&content);
    let all = messages::of(&content);
    let words = &all.skill;
    let tally = rank_tally(words, def, card.rank);
    let learned = card.rank > Rank::NONE;
    let icon = gui::image(world, &def.icon).map(|image| image.texture);
    let types: Vec<&str> = def
        .types
        .iter()
        .map(|kind| kind.get(&content).name.as_str())
        .collect();
    let band = match (card.skill.is_passive(&content), types.is_empty()) {
        (false, true) => words.active_band().to_owned(),
        (true, true) => words.passive_band().to_owned(),
        (false, false) => words.active_band_typed(types.join(" · ")),
        (true, false) => words.passive_band_typed(types.join(" · ")),
    };
    let mut shown = Card::new(kind(&content, card.skill), &band, &def.name);
    shown.insignia = def
        .types
        .first()
        .and_then(|kind| gui::image(world, &kind.get(&content).icon))
        .map(|image| image.texture);
    let style = style_of(&content, card.skill);
    shown.dress = style.dress(world);
    shown.tally = Some(&tally);
    shown.picture = icon;
    shown.close = look.closable.then_some(all.interface.close());
    shown.actions = vec![chat::card_action(&all.terminal)];
    shown.depth = look.depth;
    let response = shown.show(ui, |ui, plate| {
        if plate.name_cut {
            card::full_name(ui, &def.name);
        }
        text::show(
            ui,
            world,
            &card_overview(&content, card).styled(&content),
            TextLook::role(TextRole::CardBody, ink::INK2),
            None,
        );
        for said in deals(world, &content, card.skill) {
            card::fact(ui, &said);
        }
        status::widget::applied(ui, world, OwnerRow::of_row(card.skill));
        card::heading(ui, plate, words.heading_ranks());
        for (rank, cost) in def.each_rank().zip(&def.points) {
            let lit = rank <= card.rank;
            let color = if lit { ink::INK } else { ink::INK3 };
            ui.add(
                egui::Label::new(
                    TextRole::CardBody
                        .rich(rank_line(all, def, rank, cost.0))
                        .color(color),
                )
                .wrap(),
            );
        }
        if !def.masters.is_empty() {
            card::heading(ui, plate, words.heading_masters());
            for recipe in def.masters.iter().filter_map(|key| key.get(&content)) {
                let makes = ItemStack::summed(&recipe.makes);
                item_card::detail_line(ui, world, None, &makes);
            }
        }
        if let Some(access) = &card.node {
            let lines = access_lines(world, &content, access);
            if !lines.is_empty() {
                let heading = if learned {
                    words.heading_unlocked_by()
                } else {
                    words.heading_costs()
                };
                card::heading(ui, plate, heading);
                for (line, met) in lines {
                    item_card::detail_line(ui, world, Some(met), &line);
                }
            }
        }
        card::heading(ui, plate, words.heading_to_use());
        let needs = use_lines(world, &content, def, card.rank);
        if needs.is_empty() {
            card::fact(ui, words.nothing_needed());
        }
        for (line, met) in needs {
            item_card::detail_line(ui, world, Some(met), &line);
        }
    });
    chat::offered(
        world,
        response.actions.first(),
        ChatEmbed::Skill(card.skill),
    );
    response
}

/// What a skill's blows are made of, as the player's own character would deal them.
fn deals(world: &World, content: &Content, skill: SkillId) -> Vec<String> {
    let weapon = session::me(world).and_then(|me| equipment::weapon_damage(world, me));
    combat::effects::dealt_lines(content, OwnerRow::of_row(skill), weapon)
}

/// A skill's types, each a pill, from the right of the row they are set in.
fn type_pills(ui: &mut Ui, world: &mut World, content: &Content, def: &SkillDef) {
    ui.spacing_mut().item_spacing.x = 4.0;
    for kind in def.types.iter().rev() {
        let kind = kind.get(content);
        let icon = gui::image(world, &kind.icon).map(|image| image.texture);
        controls::kind_pill(ui, icon, &kind.name, Pill::Ink);
    }
}

/// What a skill's card says under its name. Its band already says its kind and its rank, and
/// its sections what it still needs.
fn card_overview(content: &Content, card: &SkillCard) -> LineText {
    match card.granted_by {
        Some(item) => lent_line(content, item),
        None => LineText::plain(use_line(content, card.skill, card.rank)),
    }
}

/// What a skill's tooltip says under its name, which has no band to say any of it.
fn overview(world: &World, content: &Content, def: &SkillDef, card: &SkillCard) -> LineText {
    if let Some(item) = card.granted_by {
        return lent_line(content, item);
    }
    let words = &messages::of(content).skill;
    if card.rank == Rank::NONE {
        let wanting = card.node.as_ref().and_then(|access| {
            access_lines(world, content, access)
                .into_iter()
                .find(|(_, met)| !met)
        });
        return match wanting {
            Some((line, _)) => words.not_learned_needs(line),
            None => LineText::plain(words.not_learned()),
        };
    }
    let usage = use_line(content, card.skill, card.rank);
    let (rank, count) = (card.rank.0, def.rank_count());
    LineText::plain(if card.skill.is_passive(content) {
        words.tooltip_passive(count, rank, usage)
    } else {
        words.tooltip_active(count, rank, usage)
    })
}

fn rank_tally(words: &SkillMessages, def: &SkillDef, rank: Rank) -> String {
    words.rank_tally(def.rank_count(), rank.0)
}

fn lent_line(content: &Content, item: ItemId) -> LineText {
    messages::of(content)
        .skill
        .lent_line(Mention::Item(item).span(content))
}

/// How the card of `skill` is drawn, on the two colours of its kind.
pub fn style_of(content: &Content, skill: SkillId) -> CardStyleDef {
    let finish = skill.get(content).finish.as_ref();
    let kind = if skill.is_passive(content) {
        finish::CardKind::PassiveSkill
    } else {
        finish::CardKind::ActiveSkill
    };
    CardStyleDef::of(content, finish, CardWearer::plain(kind.colours(content)))
}

fn draw_card(world: &mut World) {
    let material =
        |world: &World, skill: &SkillId| style_of(world.resource::<Content>(), *skill).material;
    hud::draw_pinned::<SkillId>(
        world,
        WindowKey::SkillCard,
        material,
        |ui, world, skill, depth| {
            let card = of(world, *skill);
            let look = CardLook {
                depth,
                ..CardLook::PINNED
            };
            show(ui, world, &card, look)
        },
    );
}

fn use_line(content: &Content, skill: SkillId, rank: Rank) -> String {
    let words = &messages::of(content).skill;
    let def = skill.get(content);
    if skill.is_passive(content) {
        return words.holds_while_known().to_owned();
    }
    let rank = rank.max(Rank::FIRST);
    let mut parts = vec![skill.targeting(content).named(words).to_owned()];
    if let Some(shape) = skill.shape_at(content, rank) {
        parts.push(area_words(words, shape));
    }
    let ranged = skill.targeting(content).in_range();
    if let Some(range) = def.range_at(rank).filter(|_| ranged) {
        parts.push(words.range_of(range.0));
    }
    if let Some(cast) = &def.cast_time {
        parts.push(words.cast_time_of(cast.seconds.0));
    }
    let cooldown = def.cooldown_at(rank);
    if cooldown.0 > 0.0 {
        parts.push(words.cooldown_of(cooldown.0));
    }
    parts.join(" · ")
}

fn area_words(words: &SkillMessages, shape: Shape) -> String {
    match shape {
        Shape::Circle { radius } => words.area_circle(radius.0),
        Shape::Rect { width, height } => words.area_rect(height.0, width.0),
        Shape::Cone { angle, length } => words.area_cone(angle.0, length.0),
        Shape::Line { length, width } => words.area_line(length.0, width.0),
    }
}

fn rank_line(all: &Messages, def: &SkillDef, rank: Rank, cost: u32) -> String {
    let changes: Vec<String> = SkillStat::VARIANTS
        .iter()
        .map(|stat| (stat, stat.change_at(def, rank)))
        .filter(|(_, change)| *change != 0.0)
        .map(|(stat, change)| {
            all.skill
                .stat_change(stat.key(), change.abs(), Direction::of(change))
        })
        .collect();
    if changes.is_empty() {
        all.skill.rank_cost(rank.0, cost)
    } else {
        all.skill
            .rank_cost_changing(rank.0, cost, all.interface.listed_words(changes))
    }
}

fn access_lines(world: &World, content: &Content, access: &NodeAccess) -> Vec<(LineText, bool)> {
    let class = access.class.get(content);
    let Some(node) = class.tree.node(access.node.as_str()) else {
        return Vec::new();
    };
    let me = session::me(world);
    let held = me
        .and_then(|me| world.get::<Learned>(me))
        .cloned()
        .unwrap_or_default();
    class
        .tree
        .requirements(node)
        .map(|requirement| {
            let met = me.is_some_and(|me| requirement.met(world, me, class, &held.0));
            (requirement.line(content), met)
        })
        .collect()
}

fn use_lines(
    world: &World,
    content: &Content,
    def: &SkillDef,
    rank: Rank,
) -> Vec<(LineText, bool)> {
    let me = session::me(world);
    let all = messages::of(content);
    let words = &all.skill;
    let requires = def.requires.as_ref();
    let requires = requires.map(|requires| condition::lowered(content, requires));
    let mut lines: Vec<(LineText, bool)> = requires
        .iter()
        .flat_map(condition::parts)
        .map(|part| {
            let met = me.is_some_and(|me| condition::holds(world, me, part));
            let what = requirement::describe(content, all, part);
            (what, met)
        })
        .collect();
    if !def.wielding.is_empty() {
        let met = me.is_some_and(|me| category::equips_any(world, me, &def.wielding));
        lines.push((category::wanted(content, &def.wielding), met));
    }
    let mana = def.mana_at(rank.max(Rank::FIRST));
    if mana > 0.0 {
        let held = me.map_or(0.0, |me| stat::current(world, me, Vital::Mana));
        lines.push((LineText::plain(words.spends_mana(mana)), held >= mana));
    }
    let bag = me.and_then(|me| world.get::<Inventory>(me));
    for stack in &def.uses_up {
        let held = bag.map_or(0, |bag| bag.count(stack.item));
        lines.push((words.spends_item(held, stack.named()), held >= stack.count));
    }
    lines
}

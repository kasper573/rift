use std::collections::BTreeMap;
use ui::drag;
use ui::egui;
use ui::float;
use ui::theme;

use bevy::prelude::*;
use ui::controls;
use ui::egui::scroll_area::{DragScroll, ScrollBarVisibility, ScrollSource};
use ui::egui::{Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, Vec2};
use ui::face::TextRole;
use ui::glyph::{self, Mark};
use ui::ink;
use ui::sheet::PANE_PAD;

use super::{
    LearnSkillsRequest, Learned, Rank, SkillId, SkillMessages, SkillTypeDef, SkillTypeId, card,
};
use crate::core::content::Content;
use crate::core::gui;
use crate::core::text::StyledLine;
use crate::systems::chat::ChatEmbed;
use crate::systems::class::{self, ClassDef, Learner, NodeKey, SkillNode, SkillPoints};
use crate::systems::hud::Carried;
use crate::systems::hud::menu::{MenuTab, MenuTabName};
use crate::systems::input::map::{self, InputAction};
use crate::systems::interface::{InterfaceIcon, InterfaceSound};
use crate::systems::messages;
use crate::systems::notification;
use crate::systems::player::session;
use crate::systems::skill::bar;
use crate::systems::terminal::chat;

const NODE_RADIUS: f32 = 24.0;
const NODE_ICON: f32 = 28.0;
const NAME_HALO: f32 = 1.0;
/// How much of a skill shows that lacks the type the tree is read by.
const UNREAD: f32 = 0.3;

pub struct SkillsMenuTab;

impl MenuTab for SkillsMenuTab {
    fn name(&self) -> MenuTabName {
        MenuTabName::Skills
    }
    fn icon(&self) -> InterfaceIcon {
        InterfaceIcon::Skills
    }
    fn opens(&self) -> InputAction {
        InputAction::OpenSkills
    }
    fn hints(&self, world: &World) -> Vec<(InputAction, String)> {
        let Some(sheet) = Sheet::of(world) else {
            return Vec::new();
        };
        let content = world.resource::<Content>();
        let words = &messages::of(content).skill;
        let def = sheet.class.get(content);
        let plan = world.resource::<SkillPlan>();
        let can: Vec<NodeInputs> = def
            .tree
            .0
            .iter()
            .filter_map(|node| NodeInputs::of(world, &sheet, def, plan, &node.key))
            .collect();
        [
            (
                InputAction::RaiseRank,
                words.raise(),
                can.iter().any(|can| can.raise),
            ),
            (
                InputAction::LowerRank,
                words.lower(),
                can.iter().any(|can| can.lower),
            ),
            (
                InputAction::CarryItem,
                words.to_the_bar(),
                can.iter().any(|can| can.slot),
            ),
            (
                InputAction::InspectSkill,
                words.open_the_card(),
                !can.is_empty(),
            ),
        ]
        .into_iter()
        .filter(|(_, _, does)| *does)
        .map(|(action, does, _)| (action, does.to_owned()))
        .collect()
    }
    fn show(&self, ui: &mut Ui, world: &mut World) {
        let room = ui.available_rect_before_wrap();
        let Some(sheet) = Sheet::of(world) else {
            let content = world.resource::<Content>().clone();
            let said = messages::of(&content).skill.no_class();
            ui.scope_builder(UiBuilder::new().max_rect(room.shrink2(PANE_PAD)), |ui| {
                ui.label(theme::faint(said));
            });
            return;
        };
        let viewport = type_filter(ui, world, room);
        let view = tree(ui, world, &sheet, viewport);
        *world.resource_mut::<TreeView>() = view;
        dock(ui, world, &sheet, room.shrink2(PANE_PAD));
    }
}

/// How the tree sat in its pane when last drawn: the viewport the tree pans within, the canvas
/// shown there and how far it is panned.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct TreeView {
    pub viewport: Rect,
    pub content: Vec2,
    pub offset: Vec2,
}

impl Default for TreeView {
    fn default() -> TreeView {
        TreeView {
            viewport: Rect::ZERO,
            content: Vec2::ZERO,
            offset: Vec2::ZERO,
        }
    }
}

/// The skill type the tree is read by: every skill that lacks it is dimmed.
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq)]
pub struct ShownSkillType(pub Option<SkillTypeId>);

/// The rank each node is picked up to in the tree, not yet confirmed.
#[derive(Resource, Default, Clone, Debug, PartialEq)]
pub struct SkillPlan(pub BTreeMap<NodeKey, Rank>);

/// Picks the server has since learned, or that lost their footing, leave the plan.
pub fn settle_plan(world: &mut World) {
    let Some(sheet) = Sheet::of(world) else {
        world.resource_mut::<SkillPlan>().0.clear();
        return;
    };
    let content = world.resource::<Content>().clone();
    let def = sheet.class.get(&content);
    let mut plan = world.resource::<SkillPlan>().clone();
    plan.0.retain(|key, rank| {
        sheet.learned.rank(key) < *rank && def.tree.node(key.as_str()).is_some()
    });
    if plan != *world.resource::<SkillPlan>() {
        *world.resource_mut::<SkillPlan>() = plan;
    }
}

pub fn forget_plan(mut plan: ResMut<SkillPlan>) {
    plan.0.clear();
}

struct Sheet {
    me: Entity,
    class: class::ClassId,
    learned: Learned,
    to_spend: SkillPoints,
}

impl Sheet {
    fn of(world: &World) -> Option<Sheet> {
        let me = session::me(world)?;
        let class = class::of(world, me)?;
        Some(Sheet {
            me,
            class,
            learned: world.get::<Learned>(me).cloned().unwrap_or_default(),
            to_spend: class::points_to_spend(world, me),
        })
    }

    fn planned_ranks(&self, plan: &SkillPlan) -> BTreeMap<NodeKey, Rank> {
        let mut ranks = self.learned.0.clone();
        for (key, rank) in &plan.0 {
            ranks.insert(key.clone(), *rank);
        }
        ranks
    }

    fn picked_cost(&self, content: &Content, def: &ClassDef, plan: &SkillPlan) -> SkillPoints {
        plan.0
            .iter()
            .filter_map(|(key, rank)| {
                let skill = def.tree.node(key.as_str())?.skill.get(content);
                Some(SkillPoints(
                    skill.cost_to(*rank).0 - skill.cost_to(self.learned.rank(key)).0,
                ))
            })
            .fold(SkillPoints(0), |sum, cost| sum + cost)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeState {
    Locked,
    Available,
    Learned,
    Maxed,
    Picked(Rank),
}

impl NodeState {
    fn named(self, words: &SkillMessages) -> String {
        match self {
            NodeState::Locked => words.state_locked().to_owned(),
            NodeState::Available => words.state_available().to_owned(),
            NodeState::Learned => words.state_learned().to_owned(),
            NodeState::Maxed => words.state_maxed().to_owned(),
            NodeState::Picked(rank) => words.state_picked(rank.0),
        }
    }
}

/// What the inputs on a node can do right now.
#[derive(Clone, Copy)]
struct NodeInputs {
    raise: bool,
    lower: bool,
    /// Whether the node's skill can go on the bar: it is learned, and not a passive.
    slot: bool,
}

impl NodeInputs {
    fn of(
        world: &World,
        sheet: &Sheet,
        def: &ClassDef,
        plan: &SkillPlan,
        key: &NodeKey,
    ) -> Option<NodeInputs> {
        let state = node_state(world, sheet, def, plan, key)?;
        let skill = def.tree.node(key.as_str())?.skill;
        let passive = skill.is_passive(world.resource::<Content>());
        Some(NodeInputs {
            raise: next_rank(world, sheet, key, state).is_some(),
            lower: plan.0.contains_key(key),
            slot: sheet.learned.rank(key) > Rank::NONE && !passive,
        })
    }
}

/// Picks one of the game's skill types, or all, to read the tree by, over the head of `room`: what
/// of the room is left under it. A game with no skill types has none to pick.
fn type_filter(ui: &mut Ui, world: &mut World, room: Rect) -> Rect {
    let content = world.resource::<Content>().clone();
    let mut types: Vec<SkillTypeId> = content.ids::<SkillTypeDef>().collect();
    if types.is_empty() {
        return room;
    }
    let all = messages::of(&content);
    types.sort_by(|a, b| {
        all.locale
            .collator()
            .compare(&a.get(&content).name, &b.get(&content).name)
    });
    let strip = Rect::from_min_size(
        room.min + PANE_PAD,
        Vec2::new(room.width() - 2.0 * PANE_PAD.x, controls::CONTROL_HEIGHT),
    );
    let shown = world.resource::<ShownSkillType>().0;
    let mut picked = shown;
    ui.scope_builder(
        UiBuilder::new()
            .id_salt("skill types")
            .max_rect(strip)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.set_clip_rect(strip.intersect(ui.clip_rect()));
            ui.label(
                TextRole::Section
                    .rich(all.skill.filter_show())
                    .color(ink::INK3),
            );
            let named = |kind: SkillTypeId| kind.get(&content).name.as_str().to_owned();
            let every = all.skill.filter_all();
            controls::combo("skill type")
                .selected_text(shown.map_or_else(|| every.to_owned(), named))
                .fitting(std::iter::once(every.to_owned()).chain(types.iter().copied().map(named)))
                .named(all.skill.filter_show())
                .show_ui(ui, |ui| {
                    if ui.selectable_label(shown.is_none(), every).clicked() {
                        picked = None;
                    }
                    for kind in types {
                        let row = ui.selectable_label(shown == Some(kind), named(kind));
                        if row.clicked() {
                            picked = Some(kind);
                        }
                        let description = kind.get(&content).description.as_str();
                        if !description.is_empty() {
                            float::tooltip(&row, |ui| {
                                ui.label(description);
                            });
                        }
                    }
                });
        },
    );
    if picked != shown {
        world.resource_mut::<ShownSkillType>().0 = picked;
        InterfaceSound::UiPick.play(world);
    }
    Rect::from_min_max(Pos2::new(room.min.x, strip.max.y + PANE_PAD.y), room.max)
}

/// The designer's canvas at its own scale, panned by dragging its background, and never past
/// its edges: the viewport is always full of canvas.
fn tree(ui: &mut Ui, world: &mut World, sheet: &Sheet, viewport: Rect) -> TreeView {
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).skill;
    let def = sheet.class.get(&content);
    let canvas = def
        .canvas()
        .unwrap_or(Rect::from_min_size(Pos2::ZERO, viewport.size()));
    let last = *world.resource::<TreeView>();
    let shown = ui.scope_builder(UiBuilder::new().id_salt("tree").max_rect(viewport), |ui| {
        ui.set_clip_rect(viewport.intersect(ui.clip_rect()));
        let mut area = egui::ScrollArea::both()
            .id_salt("tree")
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .scroll_source(ScrollSource {
                scroll_bar: false,
                drag: DragScroll::Always,
                mouse_wheel: true,
            })
            .auto_shrink([false, false]);
        let furthest = (canvas.size() - viewport.size()).max(Vec2::ZERO);
        if last.viewport == Rect::ZERO {
            if let Some(nodes) = def.tree.bounds() {
                let centred = nodes.center() - canvas.min - viewport.size() / 2.0;
                area = area.scroll_offset(centred.clamp(Vec2::ZERO, furthest));
            }
        } else if last.offset != last.offset.clamp(Vec2::ZERO, furthest) {
            // The area clamps its offset only after drawing, which would bare a strip of the
            // viewport for the frame a growing window lets more canvas in.
            area = area.scroll_offset(last.offset.clamp(Vec2::ZERO, furthest));
        }
        area.show(ui, |ui| {
            let size = canvas.size().max(viewport.size());
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Other, true, words.skill_tree())
            });
            let origin = rect.min + (size - canvas.size()) / 2.0 - canvas.min.to_vec2();
            draw_canvas(ui, world, sheet, def, Placement { origin });
        })
    });
    TreeView {
        viewport,
        content: shown.inner.content_size,
        offset: shown.inner.state.offset,
    }
}

fn draw_canvas(ui: &mut Ui, world: &mut World, sheet: &Sheet, def: &ClassDef, place: Placement) {
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).skill;
    let tree = &def.tree;
    let plan = world.resource::<SkillPlan>().clone();
    let planned = sheet.planned_ranks(&plan);
    if let Some(backdrop) = &def.backdrop
        && let Some(image) = gui::image(world, backdrop)
    {
        let frame = place.rect(def.backdrop_frame.rect());
        let drawn = place.rect(def.backdrop_frame.filled_by(image.size));
        ui.painter().with_clip_rect(frame).image(
            image.texture,
            drawn,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    let states: BTreeMap<&NodeKey, NodeState> = tree
        .0
        .iter()
        .filter_map(|node| {
            let state = node_state(world, sheet, def, &plan, &node.key)?;
            Some((&node.key, state))
        })
        .collect();
    let painter = ui.painter().clone();
    for arrow in tree.arrows() {
        let (Some(from), Some(to)) = (tree.node(arrow.from.as_str()), tree.node(arrow.to.as_str()))
        else {
            continue;
        };
        let opened = planned
            .get(arrow.from)
            .is_some_and(|held| *held >= arrow.rank);
        let color = if opened {
            ink::GOLD2
        } else {
            ink::wash(ink::LIGHT, 0.45)
        };
        let (tail, head) = (place.at(from.at.point()), place.at(to.at.point()));
        let span = head - tail;
        if span.length() > NODE_RADIUS * 2.0 {
            let dir = span.normalized();
            glyph::arrow(
                &painter,
                tail + dir * (NODE_RADIUS + 4.0),
                head - dir * (NODE_RADIUS + 6.0),
                Stroke::new(2.0, color),
                false,
            );
        }
    }
    for node in &tree.0 {
        let key = &node.key;
        let state = states[key];
        let center = place.at(node.at.point());
        let rect = Rect::from_center_size(center, Vec2::splat(NODE_RADIUS * 2.0));
        let response = ui.interact(rect, ui.id().with(("node", key)), Sense::click_and_drag());
        let skill = node.skill.get(&content);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                words.node_named(&skill.name, state.named(words)),
            )
        });
        let read = world
            .resource::<ShownSkillType>()
            .0
            .is_none_or(|kind| skill.types.contains(&kind));
        ui.scope(|ui| {
            if !read {
                ui.set_opacity(UNREAD);
            }
            draw_node(
                ui,
                world,
                &response,
                node.skill,
                state,
                sheet.learned.rank(key),
            );
        });
        node_input(ui, world, sheet, key, node.skill, state, &response);
    }
}

fn node_input(
    ui: &mut Ui,
    world: &mut World,
    sheet: &Sheet,
    key: &NodeKey,
    skill: SkillId,
    state: NodeState,
    response: &egui::Response,
) {
    let held = sheet.learned.rank(key);
    let passive = skill.is_passive(world.resource::<Content>());
    if map::drag_started(world, InputAction::CarryItem, response) {
        if held > Rank::NONE && !passive {
            drag::carry(ui.ctx(), Carried::Skill(skill));
        }
    } else if map::clicked(world, InputAction::PinToBar, response) {
        if passive {
            let refusal = super::unslotted(skill, world.resource::<Content>());
            notification::local_error(world, refusal);
        } else if held > Rank::NONE {
            bar::pin(world, super::HotbarEntry::Skill(skill));
        } else {
            InterfaceSound::UiRefuse.play(world);
        }
    } else if map::clicked(world, InputAction::LowerRank, response) {
        lower(world, sheet, key);
    } else if map::clicked(world, InputAction::InspectSkill, response) {
        card::open(world, skill, Some(response.rect));
    } else if map::clicked(world, InputAction::RaiseRank, response) {
        raise(world, sheet, key, state);
    }
    chat::shortcut(world, response, [ChatEmbed::Skill(skill)]);
    let can = NodeInputs {
        raise: next_rank(world, sheet, key, state).is_some(),
        lower: world.resource::<SkillPlan>().0.contains_key(key),
        slot: held > Rank::NONE && !passive,
    };
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).skill;
    let hint = StyledLine::new(map::hints(
        [
            (InputAction::RaiseRank, words.hint_picks_rank(), can.raise),
            (InputAction::LowerRank, words.hint_takes_back(), can.lower),
            (InputAction::InspectSkill, words.hint_shows_card(), true),
            (InputAction::PinToBar, words.hint_puts_on_bar(), can.slot),
            (InputAction::CarryItem, words.hint_carries(), can.slot),
            (
                InputAction::AddToChat,
                words.hint_adds_to_chat(),
                chat::takes_embeds(world),
            ),
        ]
        .into_iter()
        .filter(|(_, _, does)| *does)
        .map(|(action, does, _)| (action, does)),
    ));
    card::tooltip(response, world, &card::of(world, skill), Some(&hint));
}

fn node_state(
    world: &World,
    sheet: &Sheet,
    def: &ClassDef,
    plan: &SkillPlan,
    key: &NodeKey,
) -> Option<NodeState> {
    let content = world.resource::<Content>();
    let node = def.tree.node(key.as_str())?;
    let held = sheet.learned.rank(key);
    let max = Rank(node.skill.get(content).rank_count());
    Some(match plan.0.get(key) {
        Some(rank) => NodeState::Picked(*rank),
        None if held >= max => NodeState::Maxed,
        None if held > Rank::NONE => NodeState::Learned,
        None if learns(world, sheet, def, node, &sheet.planned_ranks(plan)) => NodeState::Available,
        None => NodeState::Locked,
    })
}

/// Whether the player can learn `node` once they hold `ranks`.
fn learns(
    world: &World,
    sheet: &Sheet,
    def: &ClassDef,
    node: &SkillNode,
    ranks: &BTreeMap<NodeKey, Rank>,
) -> bool {
    let learner = Learner::of(world, sheet.me, def, ranks);
    let mut asked = node.requires.iter();
    asked.all(|asked| asked.met_by(&def.tree, &learner))
}

fn next_rank(world: &World, sheet: &Sheet, key: &NodeKey, state: NodeState) -> Option<Rank> {
    if matches!(state, NodeState::Locked | NodeState::Maxed) {
        return None;
    }
    let content = world.resource::<Content>();
    let def = sheet.class.get(content);
    let skill = def.tree.node(key.as_str())?.skill.get(content);
    let plan = world.resource::<SkillPlan>();
    let current = plan.0.get(key).copied().unwrap_or(sheet.learned.rank(key));
    let next = Rank(current.0 + 1);
    let cost = SkillPoints(skill.cost_to(next).0 - skill.cost_to(current).0);
    let picked = sheet.picked_cost(content, def, plan);
    (current.0 < skill.rank_count() && picked.0 + cost.0 <= sheet.to_spend.0).then_some(next)
}

fn raise(world: &mut World, sheet: &Sheet, key: &NodeKey, state: NodeState) {
    let Some(next) = next_rank(world, sheet, key, state) else {
        InterfaceSound::UiRefuse.play(world);
        return;
    };
    world
        .resource_mut::<SkillPlan>()
        .0
        .insert(key.clone(), next);
    InterfaceSound::UiPick.play(world);
}

/// The last rank picked on the node leaves the plan, and with it every pick that stood on it.
fn lower(world: &mut World, sheet: &Sheet, key: &NodeKey) {
    let mut plan = world.resource::<SkillPlan>().clone();
    let Some(current) = plan.0.get(key).copied() else {
        InterfaceSound::UiRefuse.play(world);
        return;
    };
    let back = Rank(current.0 - 1);
    if back > sheet.learned.rank(key) {
        plan.0.insert(key.clone(), back);
    } else {
        plan.0.remove(key);
    }
    let content = world.resource::<Content>().clone();
    let def = sheet.class.get(&content);
    loop {
        let planned = sheet.planned_ranks(&plan);
        let orphan = plan
            .0
            .keys()
            .find(|picked| {
                def.tree
                    .node(picked.as_str())
                    .is_some_and(|node| !learns(world, sheet, def, node, &planned))
            })
            .cloned();
        match orphan {
            Some(orphan) => {
                plan.0.remove(&orphan);
            }
            None => break,
        }
    }
    *world.resource_mut::<SkillPlan>() = plan;
    InterfaceSound::UiMove.play(world);
}

/// Over the foot of the tree, which keeps its nodes clear of it. Drawn whether or not anything is
/// picked, its buttons faded, so nothing in it moves.
fn dock(ui: &mut Ui, world: &mut World, sheet: &Sheet, room: Rect) {
    let plan = world.resource::<SkillPlan>().clone();
    let content = world.resource::<Content>().clone();
    let def = sheet.class.get(&content);
    let picked = sheet.picked_cost(&content, def, &plan);
    let left = SkillPoints(sheet.to_spend.0.saturating_sub(picked.0));
    let dock = Rect::from_min_max(
        Pos2::new(room.min.x, room.max.y - controls::CONTROL_HEIGHT),
        room.max,
    );
    let words = &messages::of(&content).skill;
    let to_spend = (left.0 > 0).then(|| words.points_to_spend(left.0));
    let picked_now = (picked.0 > 0).then(|| words.points_picked(picked.0));
    let text = to_spend
        .into_iter()
        .chain(picked_now)
        .collect::<Vec<_>>()
        .join(" · ");
    glyph::haloed(
        ui.painter(),
        dock.left_center(),
        Align2::LEFT_CENTER,
        &text,
        TextRole::Body.font_id(),
        ink::LIGHT,
        glyph::Halo {
            color: ink::INK,
            width: NAME_HALO,
        },
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(dock)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
        |ui| {
            let planned = !plan.0.is_empty();
            let paper = [(); 2].map(|()| ui.painter().add(Shape::Noop));
            let (learn, reset) = ui
                .add_enabled_ui(planned, |ui| {
                    let learn = controls::primary(ui, words.learn());
                    float::tooltip(&learn, |ui| {
                        ui.label(words.learn_tooltip());
                    });
                    let reset = controls::button(ui, words.reset_plan());
                    float::tooltip(&reset, |ui| {
                        ui.label(words.reset_plan_tooltip());
                    });
                    (learn, reset)
                })
                .inner;
            for (under, button) in paper.into_iter().zip([&learn, &reset]) {
                let fill = Shape::rect_filled(button.rect, controls::RADIUS, ink::CREAM);
                ui.painter().set(under, fill);
            }
            if learn.clicked() {
                let ranks: Vec<(NodeKey, Rank)> = plan
                    .0
                    .iter()
                    .map(|(key, rank)| (key.clone(), *rank))
                    .collect();
                world.write_message(LearnSkillsRequest { ranks });
                InterfaceSound::UiChime.play(world);
            } else if reset.clicked() {
                world.resource_mut::<SkillPlan>().0.clear();
                InterfaceSound::UiMove.play(world);
            }
        },
    );
}

fn draw_node(
    ui: &mut Ui,
    world: &mut World,
    response: &egui::Response,
    skill: SkillId,
    state: NodeState,
    held: Rank,
) {
    let content = world.resource::<Content>().clone();
    let def = skill.get(&content);
    let center = response.rect.center();
    let painter = ui.painter();
    let hovered = response.hovered();
    let carded = card::shown(world) == Some(skill);
    let (fill, stroke) = match state {
        NodeState::Locked => (ink::wash(ink::INK, 0.8), Stroke::new(1.0, ink::INK3)),
        NodeState::Available => (ink::INK, Stroke::new(1.5, ink::GOLD)),
        NodeState::Learned | NodeState::Maxed => (ink::INK, Stroke::new(2.0, ink::LIGHT)),
        NodeState::Picked(_) => (
            ink::on(ink::INK, ink::GOLD2, 0.25),
            Stroke::new(2.5, ink::GOLD2),
        ),
    };
    if state == NodeState::Available {
        painter.circle_stroke(
            center,
            NODE_RADIUS + 4.0,
            Stroke::new(3.0, ink::wash(ink::GOLD, if hovered { 0.6 } else { 0.35 })),
        );
    }
    if carded {
        painter.circle_stroke(center, NODE_RADIUS + 4.0, Stroke::new(3.0, ink::GOLD2));
    }
    painter.circle_filled(center, NODE_RADIUS, fill);
    if state == NodeState::Locked {
        glyph::dashed_circle(painter, center, NODE_RADIUS, stroke);
    } else {
        painter.circle_stroke(center, NODE_RADIUS, stroke);
    }
    if hovered {
        painter.circle_stroke(
            center,
            NODE_RADIUS + 1.5,
            Stroke::new(1.0, ink::wash(ink::LIGHT, 0.6)),
        );
    }
    if let Some(image) = gui::image(world, &def.icon) {
        let tint = if state == NodeState::Locked {
            Color32::from_white_alpha(90)
        } else {
            Color32::WHITE
        };
        ui.put(
            Rect::from_center_size(center, Vec2::splat(NODE_ICON)),
            image.widget(Vec2::splat(NODE_ICON)).tint(tint),
        );
    }
    let painter = ui.painter();
    let corner = center + Vec2::splat(NODE_RADIUS - 4.0);
    match state {
        NodeState::Locked | NodeState::Available => {}
        NodeState::Learned | NodeState::Maxed => glyph::badge(
            painter,
            corner,
            Align2::CENTER_CENTER,
            &format!("{}/{}", held.0, def.rank_count()),
            ink::INK,
        ),
        NodeState::Picked(rank) => glyph::badge(
            painter,
            corner,
            Align2::CENTER_CENTER,
            &format!("{}→{}", held.0, rank.0),
            ink::RUBRIC,
        ),
    }
    let color = if state == NodeState::Locked {
        ink::wash(ink::LIGHT, 0.7)
    } else {
        ink::LIGHT
    };
    let name = glyph::haloed(
        painter,
        center + Vec2::new(0.0, NODE_RADIUS + 10.0),
        Align2::CENTER_CENTER,
        &def.name,
        TextRole::Small.font_id(),
        color,
        glyph::Halo {
            color: ink::INK,
            width: NAME_HALO,
        },
    );
    if state == NodeState::Locked {
        let mark = Rect::from_min_size(
            Pos2::new(name.max.x + 3.0, name.center().y - 5.0),
            Vec2::splat(10.0),
        );
        Mark::Lock.paint(painter, mark, color);
    }
}

/// Where the designer's canvas origin lands on screen.
struct Placement {
    origin: Pos2,
}

impl Placement {
    fn at(&self, point: class::CanvasPoint) -> Pos2 {
        self.origin + Vec2::new(point.x, point.y)
    }

    fn rect(&self, rect: Rect) -> Rect {
        rect.translate(self.origin.to_vec2())
    }
}

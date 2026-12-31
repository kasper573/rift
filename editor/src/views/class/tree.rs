//! The skill tree of a class on its page: its skills on a grid, dragged to a cell or onto one
//! another, and what learning the one picked asks for.

use std::collections::BTreeSet;

use engine::core::content::{ContentFile, FolderReader};
use engine::systems::class::{
    CanvasPoint, CanvasRect, ClassDef, LearnRequirement, LearnedFirst, NodeKey, SkillNode,
    SkillTree, TreeCell,
};
use engine::systems::skill::{Rank, SkillDef, SkillId};
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use ui::field as control;
use ui::{controls, face, glyph, ink, panel, theme};

use crate::forms::{self, FormChange, FormCx, name_of_thing};
use crate::keymap::EditorKey;
use crate::project::Project;
use crate::shown::{self, ShownNode};
use crate::views::snapping;
use crate::{picker, rows, schema, thumbs};

const NODE_RADIUS: f32 = 24.0;
const ICON: f32 = 28.0;
const MARGIN: f32 = 60.0;
const TALLEST: f32 = 460.0;
const LEAST: f32 = 240.0;
/// The room left beside the tree for the fields of a skill picked in it, and what stands between.
const PANEL: f32 = 330.0;
/// How many cells of a row are looked at for a free one before the next row is.
const ACROSS: u32 = 4;
/// Where a skill needed first that no node teaches is drawn from the node that needs it.
const GHOST_OFFSET: Vec2 = Vec2::new(-110.0, -30.0);

/// A node picked up off the tree, drawn under the pointer until it is let go of.
#[derive(Clone, Copy)]
struct NodeDrag {
    node: usize,
    offset: Vec2,
}

/// What the pointer or the keys did to the tree.
enum TreeAct {
    Pick(Option<usize>),
    Move(usize, TreeCell),
    /// The second can be learned once the first is.
    After(usize, usize),
    Remove(usize),
    PickArrow(TreeArrow),
    RemoveArrow(TreeArrow),
}

/// An arrow of the tree, by the requirement that draws it.
#[derive(Clone, Copy, PartialEq)]
struct TreeArrow {
    /// The node it leads to.
    then: usize,
    /// Where the requirement stands among those of the node.
    row: usize,
}

/// A tree as far as it reads.
struct ReadTree {
    tree: SkillTree,
    /// Where each requirement read of each node stands among those the file has for it.
    rows: Vec<Vec<usize>>,
}

impl ReadTree {
    /// `held`, without the requirements that still wait for what they are about, or name what is
    /// gone.
    fn of(reader: &FolderReader, held: &Value) -> Result<ReadTree, String> {
        let mut held = held.clone();
        let mut rows = Vec::new();
        for node in held.as_array_mut().into_iter().flatten() {
            let Some(asked) = requirements(node) else {
                rows.push(Vec::new());
                continue;
            };
            let read = asked
                .iter()
                .enumerate()
                .filter(|(_, row)| reader.from_json::<LearnRequirement>(row).is_ok());
            let read: Vec<usize> = read.map(|(row, _)| row).collect();
            let mut row = 0;
            asked.retain(|_| {
                row += 1;
                read.contains(&(row - 1))
            });
            rows.push(read);
        }
        let tree = reader.from_json::<SkillTree>(&held)?;
        Ok(ReadTree { tree, rows })
    }

    /// The skills to learn first of the node `then`, each with the arrow it draws.
    fn first(&self, then: usize) -> impl Iterator<Item = (TreeArrow, LearnedFirst)> + '_ {
        let rows = self.rows[then].iter().zip(&self.tree.0[then].requires);
        rows.filter_map(move |(row, asked)| Some((TreeArrow { then, row: *row }, *asked.first()?)))
    }
}

/// The requirements of `node` as its file has them.
fn requirements(node: &mut Value) -> Option<&mut Vec<Value>> {
    node.get_mut(field_name!(SkillNode, requires))?
        .as_array_mut()
}

/// Draws the tree of `class`, the panel of the skill picked in it, and what adds one.
pub(super) fn show(ui: &mut Ui, cx: &mut FormCx, class: &mut Map<String, Value>) -> FormChange {
    let place = field!(ClassDef, tree);
    let name = &place[1..];
    forms::headed(ui, cx, "Skill tree");
    let reader = cx.project.reader();
    let mut held = class.get(name).cloned().unwrap_or(Value::Array(vec![]));
    let read = match ReadTree::of(&reader, &held) {
        Ok(read) => read,
        Err(why) => {
            control::refusal(ui, &why);
            return FormChange::default();
        }
    };
    let tree = &read.tree;
    let backdrop = reader
        .row_from_json::<ClassDef>(&Value::Object(class.clone()))
        .ok()
        .and_then(|class| Some((class.backdrop?.as_str().to_owned(), class.backdrop_frame)));
    let id = ui.id().with("skill tree");
    let sought = sought(cx, tree.0.len());
    if sought.is_some() && sought != picked(ui, id) {
        pick(ui, id, sought);
    }
    let picked = picked(ui, id).filter(|picked| *picked < tree.0.len());
    ui.horizontal(|ui| {
        snapping::button(ui);
        ui.label(face::small_faint(
            "Drag a skill to a cell, or onto the one that comes after it. Unsnapped, it also stands between two.",
        ));
    });
    let act = canvas(ui, cx, &read, backdrop, (id, picked));
    let mut changed = FormChange::default();
    let mut write = |held: &Value, at: &str| {
        class.insert(name.to_owned(), held.clone());
        changed = FormChange::at(at);
    };
    let pressed = matches!(act, Some(TreeAct::Pick(Some(_))));
    match act {
        Some(TreeAct::Pick(node)) => pick(ui, id, node),
        Some(TreeAct::Move(node, cell)) => {
            let taken = tree.0.iter().enumerate();
            let blocked = taken
                .filter(|(other, _)| *other != node)
                .any(|(_, other)| other.at.point().overlaps(cell.point()));
            if blocked {
                cx.state.status = vec!["another skill stands there".to_owned()];
            } else if tree.0[node].at != cell
                && let Ok(cell) = reader.to_json(&cell)
            {
                held[node][field_name!(SkillNode, at)] = cell;
                write(&held, &format!("{place}/{node}/at"));
            }
            pick(ui, id, Some(node));
        }
        Some(TreeAct::After(first, then)) => {
            match comes_after(tree, first, then) {
                Ok(asked) => {
                    if let Ok(asked) = reader.to_json(&asked) {
                        let requires = field_name!(SkillNode, requires);
                        if requirements(&mut held[then]).is_none() {
                            held[then][requires] = Value::Array(Vec::new());
                        }
                        if let Some(rows) = requirements(&mut held[then]) {
                            cx.come_to(&format!("{place}/{then}/{requires}/{}", rows.len()));
                            rows.push(asked);
                        }
                        write(&held, &format!("{place}/{then}/{requires}"));
                    }
                }
                Err(why) => {
                    let name = |node: usize| skill_name(cx, &reader, tree.0[node].skill);
                    let said = format!("{} {why} {}", name(then), name(first));
                    cx.state.status = vec![said];
                }
            }
            pick(ui, id, Some(then));
        }
        Some(TreeAct::Remove(node)) => {
            remove_node(&read, &mut held, node);
            write(&held, place);
            pick(ui, id, None);
        }
        Some(TreeAct::PickArrow(arrow)) => {
            let TreeArrow { then, row } = arrow;
            let requires = field_name!(SkillNode, requires);
            cx.come_to(&format!("{place}/{then}/{requires}/{row}"));
            pick(ui, id, Some(then));
            ui.data_mut(|data| data.insert_temp(id.with("arrow"), arrow));
        }
        Some(TreeAct::RemoveArrow(arrow)) => {
            forget(&mut held[arrow.then], &[arrow.row]);
            write(&held, place);
            cx.state.landing.leave();
            pick(ui, id, Some(arrow.then));
        }
        None => {}
    }
    let at = format!("{place}/{}/skill", tree.0.len());
    let (_, added) = picker::row_added_by_name(ui, cx, SkillDef::TABLE, (place, &at), "Skill");
    let added = added.and_then(|path| Some((reader.id_of::<SkillDef>(&path)?, path)));
    if let Some((skill, path)) = added {
        if let Some(there) = tree.0.iter().position(|node| node.skill == skill) {
            cx.state.status = vec!["the tree teaches it already".to_owned()];
            pick(ui, id, Some(there));
        } else {
            let node = reader.to_json(&new_node(tree, skill, &path));
            if let (Ok(node), Some(nodes)) = (node, held.as_array_mut()) {
                nodes.push(node);
                write(&held, place);
                cx.state.adding_at(place, place);
                pick(ui, id, Some(tree.0.len()));
            }
        }
    }
    let reveal = id.with("reveal");
    if !changed.is_some()
        && let Some(node) = picked
    {
        let (edited, rect) = node_panel(ui, cx, class, node);
        changed = edited;
        if ui
            .data_mut(|data| data.remove_temp::<bool>(reveal))
            .is_some()
        {
            ui.scroll_to_rect(rect, None);
        }
    }
    if pressed {
        ui.data_mut(|data| data.insert_temp(reveal, true));
    }
    changed
}

/// The skill picked in the tree of the thing whose page is drawn in `ui`.
fn picked(ui: &Ui, id: Id) -> Option<usize> {
    ui.data(|data| data.get_temp(id.with("picked")))
}

fn pick(ui: &Ui, id: Id, node: Option<usize>) {
    ui.data_mut(|data| data.remove::<TreeArrow>(id.with("arrow")));
    let id = id.with("picked");
    ui.data_mut(|data| match node {
        Some(node) => {
            data.insert_temp(id, node);
        }
        None => data.remove::<usize>(id),
    });
}

/// The node the page was opened at.
fn sought(cx: &FormCx, count: usize) -> Option<usize> {
    let place = cx.state.landing.place()?;
    let within = place.pointer.strip_prefix(field!(ClassDef, tree))?;
    let node: usize = within.strip_prefix('/')?.split('/').next()?.parse().ok()?;
    (node < count).then_some(node)
}

fn skill_name(cx: &FormCx, reader: &FolderReader, skill: SkillId) -> String {
    let path = reader.path_of(skill).unwrap_or_default();
    name_of_thing(cx.project, path)
}

/// A node of `skill`, whose file is at `path`, for the first free cell of `tree`.
fn new_node(tree: &SkillTree, skill: SkillId, path: &str) -> SkillNode {
    let taken = tree.0.iter().map(|node| node.key.0.clone()).collect();
    let cells =
        (0..).map(|index: u32| TreeCell([(index % ACROSS) as f32, (index / ACROSS) as f32]));
    let mut free = cells.filter(|cell| {
        let mut nodes = tree.0.iter();
        !nodes.any(|node| node.at.point().overlaps(cell.point()))
    });
    SkillNode {
        key: NodeKey::from(rows::free_name(
            &skill
                .made_as()
                .unwrap_or_else(|| engine::core::content::name_of(path).to_owned()),
            &taken,
        )),
        skill,
        at: free.next().unwrap_or_default(),
        requires: Vec::new(),
    }
}

/// Whether the skill at `skill` can stand at `path` of the class at `class`: a tree teaches a skill
/// once, and one comes only after others of its tree that don't need it themselves.
pub(crate) fn has_place(project: &Project, class: &str, path: &str, skill: &str) -> bool {
    out_of_place(project, class, path, skill) != Some(true)
}

/// Whether it can't: nothing where `path` isn't a place of the tree, or the tree doesn't read.
fn out_of_place(project: &Project, class: &str, path: &str, skill: &str) -> Option<bool> {
    let place = field!(ClassDef, tree);
    let mut at = path.strip_prefix(place)?.strip_prefix('/')?.split('/');
    let node: usize = at.next()?.parse().ok()?;
    let class = project.laid_json(class)?;
    let held = class.pointer(place)?;
    let reader = project.reader();
    let read = ReadTree::of(&reader, held).ok()?;
    let tree = &read.tree;
    let mut nodes = tree.0.iter();
    let there = nodes.position(|other| reader.path_of(other.skill) == Some(skill));
    if at.next()? == field_name!(SkillNode, skill) {
        return Some(there.is_some_and(|there| there != node));
    }
    let row: usize = at.next()?.parse().ok()?;
    let Some(there) = there.map(|there| tree.0[there].skill) else {
        return Some(true);
    };
    let own = tree.0.get(node)?.skill;
    let mut others = read.first(node).filter(|(arrow, _)| arrow.row != row);
    let comes_before = others.any(|(_, first)| first.skill == there);
    Some(there == own || tree.depends_on(there, own) || comes_before)
}

/// What has the node `then` come after `first`, or why it can't.
fn comes_after(
    tree: &SkillTree,
    first: usize,
    then: usize,
) -> Result<LearnRequirement, &'static str> {
    let (skill, on) = (tree.0[then].skill, tree.0[first].skill);
    if tree.0[then].first().any(|first| first.skill == on) {
        return Err("comes already after");
    }
    if tree.depends_on(on, skill) {
        return Err("can't come after what needs it:");
    }
    Ok(LearnRequirement::Skill(LearnedFirst {
        skill: on,
        rank: Rank::FIRST,
    }))
}

/// Takes `node` out of `held`, the tree read, and the need of every other node for it.
fn remove_node(read: &ReadTree, held: &mut Value, node: usize) {
    let gone = read.tree.0[node].skill;
    for then in 0..read.tree.0.len() {
        let needs = read.first(then).filter(|(_, first)| first.skill == gone);
        let needs: Vec<usize> = needs.map(|(arrow, _)| arrow.row).collect();
        forget(&mut held[then], &needs);
    }
    if let Some(nodes) = held.as_array_mut() {
        nodes.remove(node);
    }
}

/// Takes the requirements at `rows` off `node`.
fn forget(node: &mut Value, rows: &[usize]) {
    let Some(asked) = requirements(node) else {
        return;
    };
    for row in rows.iter().rev() {
        asked.remove(*row);
    }
    if asked.is_empty()
        && let Some(node) = node.as_object_mut()
    {
        node.shift_remove(field_name!(SkillNode, requires));
    }
}

/// What learning the skill at `node` asks for, and which skill it is.
fn node_panel(
    ui: &mut Ui,
    cx: &mut FormCx,
    class: &mut Map<String, Value>,
    node: usize,
) -> (FormChange, Rect) {
    let place = field!(ClassDef, tree);
    let at = format!("{place}/{node}");
    let listed = schema::property(cx.root, &place[1..]);
    let Some(shape) = schema::item_of(cx.root, listed).cloned() else {
        return (FormChange::default(), Rect::NOTHING);
    };
    let Some(mut held) = class
        .get(&place[1..])
        .and_then(|tree| tree.get(node))
        .cloned()
    else {
        return (FormChange::default(), Rect::NOTHING);
    };
    let mut changed = FormChange::default();
    let card = panel::tile_across(ui, true, |ui| {
        // Where it stands is dragged.
        changed =
            forms::object_without(ui, cx, &shape, &mut held, &at, field_names!(SkillNode, at));
    });
    cx.drawn(ui, &at, card.response.rect);
    if changed.is_some()
        && let Some(kept) = class
            .get_mut(&place[1..])
            .and_then(|tree| tree.get_mut(node))
    {
        *kept = held;
    }
    (changed, card.response.rect)
}

fn canvas(
    ui: &mut Ui,
    cx: &mut FormCx,
    read: &ReadTree,
    backdrop: Option<(String, CanvasRect)>,
    (id, picked): (Id, Option<usize>),
) -> Option<TreeAct> {
    let mut act = None;
    let tree = &read.tree;
    let frame = backdrop.as_ref().map(|(_, frame)| frame.rect());
    let nodes = tree.bounds();
    let all = match (nodes, frame) {
        (Some(nodes), Some(frame)) => nodes.union(frame),
        (Some(all), None) | (None, Some(all)) => all,
        (None, None) => Rect::from_min_size(Pos2::ZERO, Vec2::ZERO),
    };
    // One more row and column than are taken, so there is a cell to drag to.
    let next = TreeCell([1.0, 1.0]).point();
    let first = TreeCell::default().point();
    let room = Vec2::new(next.x - first.x, next.y - first.y);
    let low = all.min.to_vec2().min(Vec2::ZERO);
    let wanted = all.max.to_vec2() + room - low + Vec2::splat(MARGIN * 2.0);
    // What the skill picked asks for stands under the tree, in sight with it.
    let left = ui.clip_rect().height() - PANEL;
    let height = wanted.y.clamp(LEAST, left.clamp(LEAST, TALLEST));
    // A backdrop may begin far from the first skill, so the tree opens at its skills.
    let shown_before = id.with("shown before");
    let opened =
        ui.data_mut(|data| !std::mem::replace(data.get_temp_mut_or(shown_before, false), true));
    let mut area = egui::ScrollArea::both();
    if let Some(nodes) = nodes.filter(|_| opened) {
        area = area.scroll_offset((nodes.min.to_vec2() - low).max(Vec2::ZERO));
    }
    area.id_salt(id)
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let size = wanted.max(Vec2::new(ui.available_width(), height));
            let (rect, ground) = ui.allocate_exact_size(size, Sense::click());
            let origin = rect.min + Vec2::splat(MARGIN) - low;
            let on_screen = |at: CanvasPoint| origin + Vec2::new(at.x, at.y);
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, controls::RADIUS, theme::CANVAS);
            if let (Some((image, _)), Some(frame)) = (&backdrop, frame) {
                draw_backdrop(ui, cx, &painter, image, frame.translate(origin.to_vec2()));
            }
            cells(&painter, rect, &on_screen);
            let drag: Option<NodeDrag> = ui.data(|data| data.get_temp(id.with("drag")));
            let pointer = ui.input(|input| input.pointer.latest_pos());
            let has_keys = !ui.ctx().text_edit_focused() && ui.rect_contains_pointer(rect);
            let between = snapping::is_off(ui.ctx(), has_keys);
            let carried = drag.zip(pointer).map(|(drag, at)| {
                let at = at - drag.offset - origin.to_vec2();
                (drag.node, CanvasPoint { x: at.x, y: at.y })
            });
            let place = |node: usize| match carried {
                Some((lifted, at)) if lifted == node => at,
                _ => tree.0[node].at.point(),
            };
            let drawn = arrows(&painter, cx, read, &|node| on_screen(place(node)));
            let near = ground.hover_pos().and_then(|at| nearest_arrow(&drawn, at));
            let at_hand = ui.data(|data| data.get_temp::<TreeArrow>(id.with("arrow")));
            let at_hand = at_hand.filter(|_| ground.has_focus());
            for arrow in drawn.iter().filter(|arrow| Some(arrow.arrow) == at_hand) {
                arrow.paint(&painter, theme::ACCENT);
            }
            if near.is_some() {
                ui.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if ground.clicked() {
                act = Some(near.map_or(TreeAct::Pick(None), TreeAct::PickArrow));
                if near.is_some() {
                    ground.request_focus();
                }
            }
            if let Some(arrow) = at_hand
                && ui.input_mut(|input| EditorKey::Delete.consume(input))
            {
                act = Some(TreeAct::RemoveArrow(arrow));
            }
            let onto = carried.and_then(|(lifted, at)| {
                let mut nodes = tree.0.iter().enumerate();
                let under = nodes.find(|(node, other)| {
                    let other = on_screen(other.at.point());
                    *node != lifted && other.distance(on_screen(at)) < NODE_RADIUS
                });
                under.map(|(node, _)| node)
            });
            if let Some((_, at)) = carried.filter(|_| onto.is_none()) {
                let cell = on_screen(nearest(at, between).point());
                glyph::dashed_circle(&painter, cell, NODE_RADIUS, Stroke::new(1.0, theme::ACCENT));
            }
            let mut told = Vec::new();
            for (index, node) in tree.0.iter().enumerate() {
                let center = on_screen(place(index));
                let around = Rect::from_center_size(center, Vec2::splat(NODE_RADIUS * 2.0));
                let response = ui.interact(around, id.with(index), Sense::click_and_drag());
                let name = skill_name(cx, &cx.project.reader(), node.skill);
                response.widget_info(|| {
                    let on = picked == Some(index);
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &name)
                });
                let look = NodeLook {
                    picked: picked == Some(index),
                    hovered: response.hovered() || onto == Some(index),
                    lifted: carried.is_some_and(|(lifted, _)| lifted == index),
                };
                let picture = cx.project.read_id(node.skill).and_then(|skill| {
                    let mut budget = u32::MAX;
                    let files = &cx.project.files;
                    let icons = &mut cx.state.thumbnails;
                    icons.icon(ui.ctx(), files, skill.icon.as_str(), &mut budget)
                });
                draw_node(&painter, center, look, picture.as_ref());
                painter.text(
                    center + Vec2::new(0.0, NODE_RADIUS + 4.0),
                    egui::Align2::CENTER_TOP,
                    &name,
                    face::TextRole::Small.font_id(),
                    ink::INK,
                );
                if let Some(level) = node.level() {
                    let at = center + Vec2::new(NODE_RADIUS * 0.6, -NODE_RADIUS);
                    let said = format!("Lv {level}");
                    glyph::badge(&painter, at, egui::Align2::LEFT_CENTER, &said, ink::INK2);
                }
                if response.clicked() {
                    act = Some(TreeAct::Pick(Some(index)));
                    response.request_focus();
                }
                if response.drag_started()
                    && let Some(at) = ui.input(|input| input.pointer.press_origin())
                {
                    let offset = at - center;
                    let drag = NodeDrag {
                        node: index,
                        offset,
                    };
                    ui.data_mut(|data| data.insert_temp(id.with("drag"), drag));
                }
                let keyed = response.has_focus() || picked == Some(index) && ground.has_focus();
                if keyed && ui.input_mut(|input| EditorKey::Delete.consume(input)) {
                    act = Some(TreeAct::Remove(index));
                }
                if let Some(at) = act_of_menu(&response, index) {
                    act = Some(at);
                }
                cx.drawn(ui, &format!("{}/{index}", field!(ClassDef, tree)), around);
                told.push(ShownNode {
                    name,
                    cell: node.at.0,
                    rect: Some(around.intersect(ui.clip_rect())).filter(Rect::is_positive),
                    picked: picked == Some(index),
                });
            }
            if let Some((node, at)) = carried {
                ui.ctx().request_repaint();
                if ui.input(|input| input.pointer.any_released()) {
                    ui.data_mut(|data| data.remove::<NodeDrag>(id.with("drag")));
                    act = Some(match onto {
                        Some(then) => TreeAct::After(node, then),
                        None => TreeAct::Move(node, nearest(at, between)),
                    });
                }
            }
            let cell = |cell: [f32; 2]| on_screen(TreeCell(cell).point());
            shown::skill_tree(ui.ctx(), told, cell([0.0, 0.0]), cell([1.0, 1.0]));
        });
    act
}

fn act_of_menu(response: &egui::Response, node: usize) -> Option<TreeAct> {
    let mut act = None;
    response.context_menu(|ui| {
        if ui::menu::entry(ui, "Take it out of the tree").clicked() {
            act = Some(TreeAct::Remove(node));
            ui.close();
        }
    });
    act
}

/// The cell nearest `at`, or the place between two cells where that is asked for. No cell stands
/// left of the first or over it.
fn nearest(at: CanvasPoint, between: bool) -> TreeCell {
    let steps = if between { 2.0 } else { 1.0 };
    TreeCell(
        TreeCell::at(at)
            .0
            .map(|along| ((along * steps).round() / steps).max(0.0)),
    )
}

fn draw_backdrop(ui: &Ui, cx: &mut FormCx, painter: &egui::Painter, image: &str, frame: Rect) {
    let files = &cx.project.files;
    let Some(image) = cx.state.thumbnails.image(ui.ctx(), files, image) else {
        return;
    };
    let size = Vec2::new(image.size[0] as f32, image.size[1] as f32);
    let within = CanvasRect([frame.min.x, frame.min.y, frame.width(), frame.height()]);
    let painter = painter.with_clip_rect(frame.intersect(painter.clip_rect()));
    let faint = Color32::WHITE.gamma_multiply(BACKDROP);
    painter.image(
        image.texture.id(),
        within.filled_by(size),
        thumbs::FULL_UV,
        faint,
    );
}

/// How strongly the picture behind the tree shows, the skills standing over it.
const BACKDROP: f32 = 0.5;

/// A cross at every cell in sight.
fn cells(painter: &egui::Painter, rect: Rect, on_screen: &dyn Fn(CanvasPoint) -> Pos2) {
    let ink = ink::ink_wash(0.3);
    for row in 0.. {
        let first = on_screen(TreeCell([0.0, row as f32]).point());
        if first.y > rect.bottom() {
            break;
        }
        for column in 0.. {
            let at = on_screen(TreeCell([column as f32, row as f32]).point());
            if at.x > rect.right() {
                break;
            }
            let ink = Stroke::new(1.0, ink);
            painter.hline(at.x - 4.0..=at.x + 4.0, at.y, ink);
            painter.vline(at.x, at.y - 4.0..=at.y + 4.0, ink);
        }
    }
}

/// An arrow of the tree as it is drawn.
struct DrawnArrow {
    arrow: TreeArrow,
    /// The line it runs, clear of the nodes it joins.
    line: Vec<Pos2>,
    rank: Rank,
}

impl DrawnArrow {
    fn paint(&self, painter: &egui::Painter, color: Color32) {
        let [.., before, tip] = self.line[..] else {
            return;
        };
        painter.line(self.line.clone(), Stroke::new(2.0, color));
        glyph::arrow_head(painter, tip, tip - before, 7.0, color);
        if self.rank != Rank::FIRST {
            painter.text(
                self.line[self.line.len() / 2],
                egui::Align2::CENTER_CENTER,
                format!("rank {}", self.rank.0),
                face::TextRole::Small.font_id(),
                ink::INK2,
            );
        }
    }

    fn distance(&self, at: Pos2) -> f32 {
        let parts = self.line.windows(2);
        let far = parts.map(|part| away(at, part[0], part[1]));
        far.fold(f32::INFINITY, f32::min)
    }
}

/// How far `at` is from the line between `from` and `to`.
fn away(at: Pos2, from: Pos2, to: Pos2) -> f32 {
    let span = to - from;
    let along = (at - from).dot(span) / span.length_sq().max(f32::EPSILON);
    at.distance(from + span * along.clamp(0.0, 1.0))
}

/// How near an arrow is pressed.
const NEAR: f32 = 7.0;

/// The one of `arrows` that a press at `at` is on.
fn nearest_arrow(arrows: &[DrawnArrow], at: Pos2) -> Option<TreeArrow> {
    let far = arrows.iter().map(|arrow| (arrow.arrow, arrow.distance(at)));
    let near = far.filter(|(_, far)| *far <= NEAR);
    near.min_by(|one, other| one.1.total_cmp(&other.1))
        .map(|(arrow, _)| arrow)
}

/// Draws an arrow from each skill to those that come after it, and hands back those between two
/// skills of the tree.
fn arrows(
    painter: &egui::Painter,
    cx: &FormCx,
    read: &ReadTree,
    center: &dyn Fn(usize) -> Pos2,
) -> Vec<DrawnArrow> {
    let reader = cx.project.reader();
    let tree = &read.tree;
    let cycles: BTreeSet<SkillId> = tree.cycles();
    let mut drawn = Vec::new();
    for (then, node) in tree.0.iter().enumerate() {
        for (nth, (arrow, first)) in read.first(then).enumerate() {
            let from = tree.0.iter().position(|other| other.skill == first.skill);
            if let Some(from) = from {
                let others = (0..tree.0.len()).filter(|other| ![from, then].contains(other));
                let line = line_past(center(from), center(then), others.map(center));
                let arrow = DrawnArrow {
                    arrow,
                    line,
                    rank: first.rank,
                };
                let round = cycles.contains(&node.skill) && cycles.contains(&first.skill);
                arrow.paint(painter, if round { theme::DANGER } else { ink::INK3 });
                drawn.push(arrow);
                continue;
            }
            let ghost = center(then) + GHOST_OFFSET + Vec2::new(0.0, nth as f32 * 30.0);
            let red = Stroke::new(1.0, theme::DANGER);
            glyph::dashed_circle(painter, ghost, NODE_RADIUS * 0.6, red);
            painter.text(
                ghost + Vec2::new(0.0, NODE_RADIUS * 0.6 + 4.0),
                egui::Align2::CENTER_TOP,
                format!("{}, not in the tree", skill_name(cx, &reader, first.skill)),
                face::TextRole::Small.font_id(),
                theme::DANGER,
            );
            if let [start, .., tip] = line_past(ghost, center(then), std::iter::empty())[..] {
                glyph::arrow(painter, start, tip, Stroke::new(2.0, theme::DANGER), true);
            }
        }
    }
    drawn
}

/// The line of an arrow between the middles of two nodes, which begins and ends clear of them, and
/// bends round any of the `others` that stands on the straight way.
fn line_past(from: Pos2, to: Pos2, mut others: impl Iterator<Item = Pos2>) -> Vec<Pos2> {
    let span = to - from;
    let blocked = others.any(|other| away(other, from, to) < NODE_RADIUS);
    let aside = if blocked { BEND } else { 0.0 };
    let over = from.lerp(to, 0.5) + span.normalized().rot90() * aside;
    let point = |step: u32| {
        let along = step as f32 / STEPS as f32;
        from.lerp(over, along).lerp(over.lerp(to, along), along)
    };
    let clear =
        |at: &Pos2| at.distance(from) >= NODE_RADIUS + 4.0 && at.distance(to) >= NODE_RADIUS + 6.0;
    (0..=STEPS).map(point).filter(clear).collect()
}

/// How far aside the bend of an arrow is pulled: the arrow itself passes half as far from what
/// stands in its way.
const BEND: f32 = NODE_RADIUS * 3.6;
/// How many parts the line of an arrow is drawn in.
const STEPS: u32 = 48;

#[derive(Clone, Copy)]
struct NodeLook {
    picked: bool,
    hovered: bool,
    lifted: bool,
}

fn draw_node(
    painter: &egui::Painter,
    center: Pos2,
    look: NodeLook,
    picture: Option<&thumbs::Thumbnail>,
) {
    let stroke = if look.picked {
        Stroke::new(2.5, theme::ACCENT)
    } else {
        Stroke::new(1.5, theme::BORDER)
    };
    let fill = if look.lifted {
        theme::ACCENT_SOFT
    } else {
        theme::RAISED
    };
    painter.circle_filled(center, NODE_RADIUS, fill);
    painter.circle_stroke(center, NODE_RADIUS, stroke);
    if look.hovered {
        painter.circle_stroke(center, NODE_RADIUS + 2.0, Stroke::new(1.0, ink::GOLD));
    }
    match picture {
        Some(picture) => {
            let within = Rect::from_center_size(center, Vec2::splat(ICON));
            let picture = picture.texture.id();
            painter.image(picture, within, thumbs::FULL_UV, Color32::WHITE);
        }
        None => {
            let centred = egui::Align2::CENTER_CENTER;
            let font = face::TextRole::Body.font_id();
            painter.text(center, centred, "?", font, theme::MUTED);
        }
    }
}

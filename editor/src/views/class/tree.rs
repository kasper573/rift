//! The skill tree of a class on its page: its skills on a grid, dragged to a cell or onto one
//! another, and what learning the one picked asks for.

use std::collections::BTreeSet;

use engine::core::content::{ContentFile, FolderReader};
use engine::systems::class::{
    CanvasPoint, CanvasRect, ClassDef, LearnedFirst, NodeKey, SkillNode, SkillTree, TreeCell,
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
}

/// Draws the tree of `class`, the panel of the skill picked in it, and what adds one.
pub(super) fn show(ui: &mut Ui, cx: &mut FormCx, class: &mut Map<String, Value>) -> FormChange {
    let place = field!(ClassDef, tree);
    let name = &place[1..];
    forms::headed(ui, cx, "Skill tree");
    let reader = cx.project.reader();
    let held = class.get(name).cloned().unwrap_or(Value::Array(vec![]));
    let mut tree = match reader.from_json::<SkillTree>(&answered(&held)) {
        Ok(tree) => tree,
        Err(why) => {
            control::refusal(ui, &why);
            return FormChange::default();
        }
    };
    let backdrop = reader
        .row_from_json::<ClassDef>(&Value::Object(class.clone()))
        .ok()
        .and_then(|class| Some((class.backdrop?.as_str().to_owned(), class.backdrop_frame)));
    let id = ui.id().with("skill tree");
    if let Some(sought) = sought(cx, tree.0.len()) {
        pick(ui, id, Some(sought));
    }
    let picked = picked(ui, id).filter(|picked| *picked < tree.0.len());
    ui.label(face::small_faint(
        "Drag a skill to a cell, or onto the one that comes after it. Alt stands it between two.",
    ));
    let act = canvas(ui, cx, &tree, backdrop, (id, picked));
    let mut changed = FormChange::default();
    let mut write = |tree: &SkillTree, at: &str| {
        let Ok(told) = reader.to_json(tree) else {
            return;
        };
        class.insert(name.to_owned(), told);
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
            } else if tree.0[node].at != cell {
                tree.0[node].at = cell;
                write(&tree, &format!("{place}/{node}/at"));
            }
            pick(ui, id, Some(node));
        }
        Some(TreeAct::After(first, then)) => {
            match comes_after(&mut tree, first, then) {
                Ok(()) => write(&tree, &format!("{place}/{then}/after")),
                Err(why) => {
                    let name = |node: usize| skill_name(cx, &reader, tree.0[node].skill);
                    let said = format!("{} {why} {}", name(then), name(first));
                    cx.state.status = vec![said];
                }
            }
            pick(ui, id, Some(then));
        }
        Some(TreeAct::Remove(node)) => {
            remove_node(&mut tree, node);
            write(&tree, place);
            pick(ui, id, None);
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
            add_node(&mut tree, skill, &path);
            write(&tree, place);
            cx.state.adding_at(place, place);
            pick(ui, id, Some(tree.0.len() - 1));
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
    let (place, _) = cx.state.landing.marked()?;
    let within = place.pointer.strip_prefix(field!(ClassDef, tree))?;
    let node: usize = within.strip_prefix('/')?.split('/').next()?.parse().ok()?;
    (node < count).then_some(node)
}

fn skill_name(cx: &FormCx, reader: &FolderReader, skill: SkillId) -> String {
    let path = reader.path_of(skill).unwrap_or_default();
    name_of_thing(cx.project, path)
}

/// Adds a node of `skill`, whose file is at `path`, in the first free cell.
pub(crate) fn add_node(tree: &mut SkillTree, skill: SkillId, path: &str) {
    let taken = tree.0.iter().map(|node| node.key.0.clone()).collect();
    let cells =
        (0..).map(|index: u32| TreeCell([(index % ACROSS) as f32, (index / ACROSS) as f32]));
    let mut free = cells.filter(|cell| {
        let mut nodes = tree.0.iter();
        !nodes.any(|node| node.at.point().overlaps(cell.point()))
    });
    let node = SkillNode {
        key: NodeKey::from(rows::free_name(
            &skill
                .made_as()
                .unwrap_or_else(|| engine::core::content::name_of(path).to_owned()),
            &taken,
        )),
        skill,
        at: free.next().unwrap_or_default(),
        after: Vec::new(),
        level: None,
        requires: None,
    };
    tree.0.push(node);
}

/// Why the skill at `skill` can't stand at `path` of the class at `class`: a tree teaches a skill
/// once, and one comes only after others of its tree that don't need it themselves.
pub(crate) fn out_of_place(
    project: &Project,
    class: &str,
    path: &str,
    skill: &str,
) -> Option<String> {
    let place = field!(ClassDef, tree);
    let mut at = path.strip_prefix(place)?.strip_prefix('/')?.split('/');
    let node: usize = at.next()?.parse().ok()?;
    let class = project.laid_json(class)?;
    let held = class.pointer(place)?;
    let reader = project.reader();
    let tree = reader.from_json::<SkillTree>(&answered(held)).ok()?;
    let mut nodes = tree.0.iter();
    let there = nodes.position(|other| reader.path_of(other.skill) == Some(skill));
    if at.next()? == field_name!(SkillNode, skill) {
        let twice = there.is_some_and(|there| there != node);
        return twice.then(|| "is in the tree already".to_owned());
    }
    let row: usize = at.next()?.parse().ok()?;
    let Some(there) = there.map(|there| tree.0[there].skill) else {
        return Some("isn't in the tree".to_owned());
    };
    let own = tree.0.get(node)?.skill;
    let rows = held.get(node)?.get(field_name!(SkillNode, after));
    let mut rows = rows.and_then(Value::as_array)?.iter().enumerate();
    let names = |first: &Value| {
        let named = first.get(field_name!(LearnedFirst, skill));
        named.and_then(Value::as_str) == Some(skill)
    };
    let why = if there == own {
        "is the skill itself"
    } else if tree.depends_on(there, own) {
        "comes after it"
    } else if rows.any(|(other, first)| other != row && names(first)) {
        "comes before it already"
    } else {
        return None;
    };
    Some(why.to_owned())
}

/// `tree` without the rows that still wait for which skill comes first.
fn answered(tree: &Value) -> Value {
    let mut tree = tree.clone();
    for node in tree.as_array_mut().into_iter().flatten() {
        let after = node.get_mut(field_name!(SkillNode, after));
        if let Some(after) = after.and_then(Value::as_array_mut) {
            after.retain(|first| first.get(field_name!(LearnedFirst, skill)).is_some());
        }
    }
    tree
}

/// Has the node `then` come after `first`, or says why it can't.
fn comes_after(tree: &mut SkillTree, first: usize, then: usize) -> Result<(), &'static str> {
    let (skill, on) = (tree.0[then].skill, tree.0[first].skill);
    if tree.0[then].after.iter().any(|first| first.skill == on) {
        return Err("comes already after");
    }
    if tree.depends_on(on, skill) {
        return Err("can't come after what needs it:");
    }
    tree.0[then].after.push(LearnedFirst {
        skill: on,
        rank: Rank::FIRST,
    });
    Ok(())
}

/// Takes `node` out of `tree`, and the need of every other node for it.
pub(crate) fn remove_node(tree: &mut SkillTree, node: usize) {
    let gone = tree.0.remove(node);
    for other in &mut tree.0 {
        other.after.retain(|first| first.skill != gone.skill);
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
    tree: &SkillTree,
    backdrop: Option<(String, CanvasRect)>,
    (id, picked): (Id, Option<usize>),
) -> Option<TreeAct> {
    let mut act = None;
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
            if ground.clicked() {
                act = Some(TreeAct::Pick(None));
            }
            let drag: Option<NodeDrag> = ui.data(|data| data.get_temp(id.with("drag")));
            let pointer = ui.input(|input| input.pointer.latest_pos());
            let between = ui.input(|input| EditorKey::Unsnapped.held(input));
            let carried = drag.zip(pointer).map(|(drag, at)| {
                let at = at - drag.offset - origin.to_vec2();
                (drag.node, CanvasPoint { x: at.x, y: at.y })
            });
            let place = |node: usize| match carried {
                Some((lifted, at)) if lifted == node => at,
                _ => tree.0[node].at.point(),
            };
            arrows(&painter, cx, tree, &|node| on_screen(place(node)));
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

/// An arrow from each skill to those that come after it.
fn arrows(painter: &egui::Painter, cx: &FormCx, tree: &SkillTree, center: &dyn Fn(usize) -> Pos2) {
    let reader = cx.project.reader();
    let cycles: BTreeSet<SkillId> = tree.cycles();
    for (then, node) in tree.0.iter().enumerate() {
        for (nth, first) in node.after.iter().enumerate() {
            let from = tree.0.iter().position(|other| other.skill == first.skill);
            if let Some(from) = from {
                let round = cycles.contains(&node.skill) && cycles.contains(&first.skill);
                let color = if round { theme::DANGER } else { ink::INK3 };
                arrow(painter, center(from), center(then), color, false);
                if first.rank != Rank::FIRST {
                    let middle = center(from).lerp(center(then), 0.5);
                    painter.text(
                        middle,
                        egui::Align2::CENTER_CENTER,
                        format!("rank {}", first.rank.0),
                        face::TextRole::Small.font_id(),
                        ink::INK2,
                    );
                }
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
            arrow(painter, ghost, center(then), theme::DANGER, true);
        }
    }
}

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

/// An arrow between the middles of two nodes, which begins and ends clear of them.
fn arrow(painter: &egui::Painter, from: Pos2, to: Pos2, color: Color32, dashed: bool) {
    let span = to - from;
    if span.length() <= NODE_RADIUS * 2.0 {
        return;
    }
    let way = span.normalized();
    glyph::arrow(
        painter,
        from + way * (NODE_RADIUS + 4.0),
        to - way * (NODE_RADIUS + 6.0),
        Stroke::new(2.0, color),
        dashed,
    );
}

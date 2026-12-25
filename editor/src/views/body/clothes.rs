//! *Clothes*: a group of the wardrobe at a time, its pieces pictured on the body, and the fields of
//! the group or of the piece that is open.

use engine::core::content::Content;
use engine::core::content::locate::escape;
use engine::systems::actor::body::{BodyDef, ChosenByPlayers, WardrobeGroup, WardrobePiece};
use engine::systems::actor::look::LookFraming;
use engine::systems::actor::skeleton::{BodyRegion, ClothesGroup, PieceKey};
use engine::systems::actor::{Appearance, BodyId, Pieces};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Rect, Sense, Stroke, Ui, Vec2};
use ui::{controls, drag, face, form, input, list_row, menu, theme, words};

use super::page::{heading, standing, told, with_page};
use crate::app::Editor;
use crate::forms;
use crate::keymap::EditorKey;
use crate::names::in_words;
use crate::project::ContentEdit;
use crate::schema;
use crate::shown;
use crate::views::returned;

const TILE: Vec2 = Vec2::new(84.0, 84.0);

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, body: &BodyDef) {
    if body.wardrobe.is_empty() {
        return;
    }
    heading(
        editor,
        ui,
        "Clothes",
        "Click a piece and the body wears it.",
    );
    let view = editor.views.body.views.view(key);
    let group = view
        .group
        .clone()
        .filter(|group| body.wardrobe.contains_key(group));
    let Some(group) = group.or_else(|| body.wardrobe.keys().next().cloned()) else {
        return;
    };
    let of = &body.wardrobe[&group];
    groups(editor, ui, key, body, &group);
    tiles(editor, ui, key, body, &group, of);
    ui.horizontal(|ui| {
        if let Some(name) = named(ui, "Piece", |name| {
            let taken = body.pieces().any(|(_, known, _)| known.as_str() == name);
            taken.then_some("It has a piece of that name.")
        }) {
            add_piece(editor, key, &group, &name);
        }
    });
    let open = editor.views.body.views.view(key).piece.clone();
    match open.and_then(|piece| Some((of.pieces.get(&piece)?, piece))) {
        Some((held, piece)) => piece_fields(editor, ui, key, body, (&group, &piece, held)),
        None => group_fields(editor, ui, key, &group, of),
    }
    ui.add_space(8.0);
}

/// Gives the body at `key` a group of clothes called `name`, for the part of the body of that name.
pub fn add_group(editor: &mut Editor, key: &str, name: &str) -> bool {
    let edit = ContentEdit::new(format!("Give {} a group of clothes", editor.name_of(key)));
    let group = ClothesGroup::new(name);
    let added = editor.change(edit, key, |body: &mut BodyDef| {
        let fresh = WardrobeGroup {
            label: String::new(),
            covers: vec![BodyRegion::new(name)],
            hides: Vec::new(),
            pieces: Default::default(),
        };
        body.wardrobe.entry(group.clone()).or_insert(fresh);
        Ok(())
    });
    if added && editor.views.body.views.contains(key) {
        let view = editor.views.body.views.view_mut(key);
        view.group = Some(group);
        view.piece = None;
    }
    added
}

/// Hangs a piece called `name` in `group` of the body at `key`, which has no model until one is
/// chosen.
pub fn add_piece(editor: &mut Editor, key: &str, group: &ClothesGroup, name: &str) -> bool {
    let edit = ContentEdit::new(format!("Hang {name} in {}'s wardrobe", editor.name_of(key)));
    let piece = PieceKey::new(name);
    let added = editor.change(edit, key, |body: &mut BodyDef| {
        let group = body.wardrobe.get_mut(group).ok_or("the group is gone")?;
        let fresh = WardrobePiece {
            id: None,
            files: Vec::new(),
            only_here: false,
            covers: None,
            hides: None,
            texture: None,
            masks: Default::default(),
        };
        group.pieces.insert(piece.clone(), fresh);
        Ok(())
    });
    if added && editor.views.body.views.contains(key) {
        editor.views.body.views.view_mut(key).piece = Some(piece);
    }
    added
}

/// Hangs `piece` in the group `to` of the body at `key` instead of in `from`, as whole as it was.
pub fn move_piece(
    editor: &mut Editor,
    key: &str,
    (piece, from): (&PieceKey, &ClothesGroup),
    to: &ClothesGroup,
) -> bool {
    let named = editor.name_of(key);
    let edit = ContentEdit::new(format!("Move {piece} to {to} in {named}'s wardrobe"));
    let moved = editor.change(edit, key, |body: &mut BodyDef| {
        if !body.wardrobe.contains_key(to) {
            return Err("the group is gone".to_owned());
        }
        let of = body.wardrobe.get_mut(from).ok_or("the group is gone")?;
        let held = of.pieces.shift_remove(piece).ok_or("the piece is gone")?;
        body.wardrobe[to].pieces.insert(piece.clone(), held);
        Ok(())
    });
    if moved && editor.views.body.views.contains(key) {
        let view = editor.views.body.views.view_mut(key);
        if view.wears.get(from) == Some(piece) {
            view.wears.remove(from);
            view.wears.insert(to.clone(), piece.clone());
        }
        view.group = Some(to.clone());
        view.piece = Some(piece.clone());
    }
    moved
}

/// Takes `piece` out of the wardrobe of the body at `key`, and off the body where it has it on, and
/// says who can't sign in while it is gone.
pub fn remove_piece(
    editor: &mut Editor,
    key: &str,
    group: &ClothesGroup,
    piece: &PieceKey,
) -> bool {
    let named = editor.name_of(key);
    let edit = ContentEdit::new(format!("Take {piece} out of {named}'s wardrobe"));
    let mut chosen = false;
    let removed = editor.change(edit, key, |body: &mut BodyDef| {
        chosen = body
            .players_choose
            .contains(&ChosenByPlayers::Clothes(group.clone()));
        let group = body.wardrobe.get_mut(group).ok_or("the group is gone")?;
        group.pieces.shift_remove(piece);
        body.wears.retain(|worn| worn != piece);
        Ok(())
    });
    if removed && chosen {
        editor.tell_undoable(format!(
            "{piece} is gone. Characters who wear it can't sign in while it is."
        ));
    }
    if removed && editor.views.body.views.contains(key) {
        let view = editor.views.body.views.view_mut(key);
        view.piece = None;
        view.wears.retain(|_, worn| worn != piece);
    }
    removed
}

fn groups(editor: &mut Editor, ui: &mut Ui, key: &str, body: &BodyDef, group: &ClothesGroup) {
    let title = |group: &ClothesGroup| group_title(body, group);
    let mut picked = group.clone();
    let row = ui.horizontal_wrapped(|ui| {
        controls::combo(("clothes of", key))
            .named("Group of clothes")
            .selected_text(title(group))
            .width(150.0)
            .show_ui(ui, |ui| {
                for known in body.wardrobe.keys() {
                    ui.selectable_value(&mut picked, known.clone(), title(known));
                }
            });
        let count = body.wardrobe[group].pieces.len();
        ui.label(face::small_faint(words::counted(count, "piece")));
        if controls::remove(ui, &format!("Remove {}", title(group))).clicked() {
            let edit = ContentEdit::new(format!(
                "Remove {} of {}",
                title(group),
                editor.name_of(key)
            ));
            editor.change(edit, key, |body: &mut BodyDef| {
                let gone = body.wardrobe.shift_remove(group);
                let gone = gone.map(|group| group.pieces).unwrap_or_default();
                body.wears.retain(|worn| !gone.contains_key(worn));
                body.players_choose
                    .retain(|chosen| *chosen != ChosenByPlayers::Clothes(group.clone()));
                Ok(())
            });
        }
        let taken = |name: &str| {
            let taken = body.wardrobe.contains_key(&ClothesGroup::new(name));
            taken.then_some("It has a group of that name.")
        };
        if let Some(name) = named(ui, "Group", taken) {
            add_group(editor, key, &name);
        }
    });
    let dragged = drag::carried::<DraggedPiece>(ui.ctx())
        .filter(|dragged| dragged.body == key && dragged.group == *group);
    if let Some(dragged) = dragged
        && let Some(to) = dropped_on(ui, row.response.rect, body, group)
    {
        move_piece(editor, key, (&dragged.piece, group), &to);
    }
    if picked != *group {
        let view = editor.views.body.views.view_mut(key);
        view.group = Some(picked);
        view.piece = None;
    }
}

/// A piece of the wardrobe of `body` on its way to another of its groups.
#[derive(Clone)]
struct DraggedPiece {
    body: String,
    group: ClothesGroup,
    piece: PieceKey,
}

fn group_title(body: &BodyDef, group: &ClothesGroup) -> String {
    let label = &body.wardrobe[group].label;
    if label.is_empty() {
        in_words(group.as_str())
    } else {
        label.clone()
    }
}

/// The other groups, laid over `row` while a piece of `group` is dragged, and the one it was let
/// go of on.
fn dropped_on(ui: &Ui, row: Rect, body: &BodyDef, group: &ClothesGroup) -> Option<ClothesGroup> {
    let mut onto = None;
    egui::Area::new(ui.id().with("groups to drop on"))
        .order(egui::Order::Foreground)
        .fixed_pos(row.min)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(row.width());
                ui.label(face::small_faint("Let go on the group it goes to"));
                ui.horizontal_wrapped(|ui| {
                    for other in body.wardrobe.keys().filter(|other| *other != group) {
                        let target = controls::button(ui, group_title(body, other));
                        shown::drop_group(ui.ctx(), other.as_str(), target.rect);
                        if target.contains_pointer() {
                            controls::focus_ring(ui.painter(), target.rect, controls::RADIUS);
                        }
                        if drag::dropped::<DraggedPiece>(&target).is_some() {
                            onto = Some(other.clone());
                        }
                    }
                });
            });
        });
    onto
}

fn tiles(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    body: &BodyDef,
    group: &ClothesGroup,
    of: &WardrobeGroup,
) {
    let built = super::built(editor, key);
    let mut removed = None;
    let mut drawn: Vec<(PieceKey, Rect)> = Vec::new();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for piece in of.pieces.keys() {
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click_and_drag());
            drawn.push((piece.clone(), rect));
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), piece.as_str())
            });
            let view = editor.views.body.views.view_mut(key);
            let worn = view.wears.get(group) == Some(piece);
            let open = view.piece.as_ref() == Some(piece);
            if response.drag_started() && body.wardrobe.len() > 1 {
                let carried = DraggedPiece {
                    body: key.to_owned(),
                    group: group.clone(),
                    piece: piece.clone(),
                };
                drag::carry(ui.ctx(), carried);
            }
            if response.clicked() {
                response.request_focus();
                if worn && open {
                    view.wears.remove(group);
                } else {
                    view.wears.insert(group.clone(), piece.clone());
                }
                view.piece = Some(piece.clone());
            }
            if response.has_focus() && ui.input_mut(|input| EditorKey::Delete.consume(input)) {
                removed = Some(piece.clone());
            }
            if ui.is_rect_visible(rect) {
                let picture = built
                    .as_ref()
                    .and_then(|(content, id)| wearing(content, *id, piece))
                    .and_then(|look| editor.views.look.picture(&look, LookFraming::Body));
                let has_on = body.wears.contains(piece);
                tile(ui, rect, piece, picture, worn || open, has_on);
            }
            if response.has_focus() {
                controls::focus_ring(ui.painter(), rect, controls::RADIUS);
            }
        }
    });
    let pointer = |piece: &PieceKey| {
        format!(
            "/wardrobe/{}/pieces/{}",
            escape(group.as_str()),
            escape(piece.as_str())
        )
    };
    with_page(editor, ui, key, |ui, cx| {
        for (piece, rect) in &drawn {
            let pointer = pointer(piece);
            let stands = standing(cx, &pointer, true);
            told(
                ui,
                cx,
                (piece.as_str(), &pointer),
                &stands,
                String::new(),
                *rect,
            );
        }
    });
    if let Some(piece) = removed {
        remove_piece(editor, key, group, &piece);
    }
}

/// The body with nothing on but what it has of itself and `piece`.
fn wearing(content: &Content, body: BodyId, piece: &PieceKey) -> Option<Appearance> {
    let piece = content.try_built::<Pieces>()?.of(content, body, piece)?;
    Some(Appearance {
        pieces: vec![piece],
        ..Appearance::of(body)
    })
}

fn tile(
    ui: &Ui,
    rect: Rect,
    piece: &PieceKey,
    picture: Option<egui::TextureId>,
    lit: bool,
    has_on: bool,
) {
    let painter = ui.painter_at(rect);
    let edge = if lit { theme::ACCENT } else { theme::BORDER };
    let stroke = Stroke::new(if lit { 2.0 } else { 1.0 }, edge);
    painter.rect(
        rect,
        controls::RADIUS,
        theme::INPUT,
        stroke,
        egui::StrokeKind::Inside,
    );
    let words = 18.0;
    let room = Rect::from_min_max(rect.min, rect.max - Vec2::new(0.0, words)).shrink(4.0);
    if let Some(texture) = picture {
        let side = room.height().min(room.width());
        let place = Rect::from_center_size(room.center(), Vec2::splat(side));
        let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        painter.image(texture, place, whole, egui::Color32::WHITE);
    }
    let name = ui::words::clip(piece.as_str(), 13);
    painter.text(
        egui::pos2(rect.center().x, rect.max.y - words / 2.0),
        egui::Align2::CENTER_CENTER,
        name,
        egui::FontId::proportional(11.0),
        if has_on { theme::ACCENT } else { theme::TEXT },
    );
}

fn piece_fields(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    body: &BodyDef,
    (group, piece, held): (&ClothesGroup, &PieceKey, &WardrobePiece),
) {
    let mut on = body.wears.contains(piece);
    let mut removed = false;
    let mut left = false;
    let mut to = group.clone();
    let mut elsewhere = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(piece.as_str()).strong());
            if controls::check(ui, &mut on, "Has it on of itself").changed() {
                let edit = ContentEdit::new(format!("Dress {} in {piece}", editor.name_of(key)));
                editor.change(edit, key, |body: &mut BodyDef| {
                    body.wears.retain(|worn| worn != piece);
                    if on {
                        body.wears.push(piece.clone());
                    }
                    Ok(())
                });
            }
            if body.wardrobe.len() > 1 {
                controls::combo(("group of the piece", key))
                    .named("The group it hangs in")
                    .selected_text(group_title(body, group))
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for known in body.wardrobe.keys() {
                            let title = group_title(body, known);
                            ui.selectable_value(&mut to, known.clone(), title);
                        }
                    });
            }
            elsewhere =
                !held.files.is_empty() && controls::button(ui, returned::EDIT_ELSEWHERE).clicked();
            left = controls::faded(ui, "Its group").clicked();
            removed = controls::remove(ui, &format!("Remove {piece}")).clicked();
        });
        let at = format!(
            "/wardrobe/{}/pieces/{}",
            escape(group.as_str()),
            escape(piece.as_str())
        );
        let changed = edited(editor, ui, key, (&at, &["wardrobe", "pieces"]), held, &[]);
        if let Some(changed) = changed {
            let edit = ContentEdit::new(format!("Change {piece} of {}", editor.name_of(key)));
            editor.change(edit, key, |body: &mut BodyDef| {
                let group = body.wardrobe.get_mut(group).ok_or("the group is gone")?;
                group.pieces.insert(piece.clone(), changed);
                Ok(())
            });
        }
    });
    if elsewhere && let Some(model) = held.files.first() {
        crate::import::elsewhere::edit(editor, model.as_str());
    }
    if to != *group {
        move_piece(editor, key, (piece, group), &to);
    }
    if left {
        editor.views.body.views.view_mut(key).piece = None;
    }
    if removed {
        remove_piece(editor, key, group, piece);
    }
}

fn group_fields(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    group: &ClothesGroup,
    held: &WardrobeGroup,
) {
    let at = format!("/wardrobe/{}", escape(group.as_str()));
    if let Some(changed) = edited(editor, ui, key, (&at, &["wardrobe"]), held, &["pieces"]) {
        let edit = ContentEdit::new(format!("Change {group} of {}", editor.name_of(key)));
        editor.change(edit, key, |body: &mut BodyDef| {
            body.wardrobe.insert(group.clone(), changed);
            Ok(())
        });
    }
}

/// `held`, an entry of the maps `maps` of a body, one within the other, as an edit of its fields at
/// `at` leaves it, those `hidden` left out.
pub(super) fn edited<Held: Clone + Serialize + DeserializeOwned>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (at, maps): (&str, &[&str]),
    held: &Held,
    hidden: &[&str],
) -> Option<Held> {
    let mut value: Value = serde_json::to_value(held).ok()?;
    let changed = with_page(editor, ui, key, |ui, cx| {
        let mut shape = cx.root;
        for map in maps {
            let field = schema::non_null(cx.root, schema::property(shape, map));
            let schema::SchemaKind::Map(entry) = schema::kind(cx.root, field) else {
                return false;
            };
            shape = schema::resolve(cx.root, entry);
        }
        forms::object_without(ui, cx, shape, &mut value, at, hidden).is_some()
    });
    if changed != Some(true) {
        return None;
    }
    match serde_json::from_value(value) {
        Ok(changed) => Some(changed),
        Err(error) => {
            editor.warn(error.to_string());
            None
        }
    }
}

/// A button that adds a `noun` by the name typed under it, refused as `taken` says.
pub(super) fn named(
    ui: &mut Ui,
    noun: &str,
    taken: impl Fn(&str) -> Option<&'static str>,
) -> Option<String> {
    let adder = list_row::adder(ui, true, noun);
    let id = adder.id.with("name");
    let popup = egui::Popup::menu(&adder)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(220.0)
        .show(|ui| {
            if menu::opened_afresh(ui, id) {
                clear_draft(ui, id);
            }
            let mut typed = draft_of(ui, id).unwrap_or_default();
            let field = menu::typed_in(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut typed).hint_text("Its name"))
            });
            if field.changed() {
                set_draft(ui, id, &typed);
            }
            input::default_focus(ui, &field);
            let name = typed.trim().to_lowercase().replace(' ', "_");
            let refused = taken(&name);
            if let Some(refused) = refused {
                form::hint(ui, refused);
            }
            let ready = !name.is_empty() && refused.is_none();
            let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
            if (controls::button_if(ui, ready, "Add").clicked() || confirmed) && ready {
                clear_draft(ui, id);
                ui.close();
                return Some(name);
            }
            None
        });
    popup.and_then(|popup| popup.inner)
}

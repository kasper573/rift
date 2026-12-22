//! The catalogue: the game's kinds as cards on eight shelves, docked under the stage, with the
//! hotbar of the kinds a designer uses most. A click on a card arms its kind; the search looks
//! across every shelf; every shelf ends with a card that makes a new kind of it.

use std::sync::Arc;

use engine::core::content::{ContentFile, FolderReader, parent_of, table_of};
use engine::core::script::ScriptDef;
use engine::systems::area::landform::LandDef;
use engine::systems::area::prop::{PropDef, StrewDef};
use engine::systems::area::{BlueprintDef, ClimateDef, LightingDef, SoundscapeDef, TerrainDef};
use engine::systems::build::{BuildingStyleDef, ClimbDef, FloorDef, RoofDef, WallDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::population::PopulationDef;
use engine::systems::region::naming::LandNamesDef;
use engine::systems::way::WayDef;
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use ui::egui;
use ui::egui::{Rect as ERect, Stroke as EStroke, Ui, Vec2};
use ui::input;
use ui::theme;

use super::AreaSnapshot;
use super::kinds::{Armed, GroundBrush, PlainKind, Shelf};
use crate::app::Editor;
use crate::icons::{self, IconTone};
use crate::keymap::EditorKey;
use crate::shown::{self, ShownCard, ShownSlot};
use crate::tabs::file_title;
use crate::user::UserFolder;
use ui::glyph::Mark;

const CARD: Vec2 = Vec2::new(96.0, 104.0);
const GAP: f32 = 8.0;

/// How many kinds the hotbar holds.
pub const SLOTS: usize = 9;

/// The kinds a designer keeps at hand in a game: each slot's kind, and whether it was pinned
/// there. The slots not pinned hold the kinds used last, most recent first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotbar {
    slots: [Option<Armed>; SLOTS],
    pinned: [bool; SLOTS],
}

impl Hotbar {
    pub fn slot(&self, slot: usize) -> Option<&Armed> {
        self.slots.get(slot)?.as_ref()
    }

    pub fn pinned(&self, slot: usize) -> bool {
        self.pinned.get(slot).copied().unwrap_or(false)
    }

    /// Whether no slot holds a kind yet.
    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    /// Takes `kind` as the one used last: it goes first among the slots not pinned, unless a
    /// slot holds it already.
    pub fn used(&mut self, kind: Armed) {
        if self.slots.iter().flatten().any(|held| *held == kind) {
            return;
        }
        let free: Vec<usize> = (0..SLOTS).filter(|slot| !self.pinned[*slot]).collect();
        let mut held: Vec<Armed> = free
            .iter()
            .filter_map(|slot| self.slots[*slot].take())
            .collect();
        held.insert(0, kind);
        for (slot, kind) in free.into_iter().zip(held) {
            self.slots[slot] = Some(kind);
        }
    }

    /// Pins `kind` to `slot`, off whatever other slot held it.
    pub fn pin(&mut self, slot: usize, kind: Armed) {
        if slot >= SLOTS {
            return;
        }
        for other in 0..SLOTS {
            if self.slots[other].as_ref() == Some(&kind) {
                self.slots[other] = None;
                self.pinned[other] = false;
            }
        }
        self.slots[slot] = Some(kind);
        self.pinned[slot] = true;
    }

    /// Keeps the kinds whose files moved, where `moved` tells they went.
    pub fn follow(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        for kind in self.slots.iter_mut().flatten() {
            if let Armed::File(path) = kind
                && let Some(to) = moved(path)
            {
                *path = to;
            }
        }
    }
}

/// What the catalogue of a view shows: the shelf picked, what is searched for, and its cards
/// as last listed.
#[derive(Default)]
pub struct Catalogue {
    pub shelf: Shelf,
    pub search: String,
    /// Whether the search takes the keyboard on the next frame.
    pub focus_search: bool,
    listed: Option<Listing>,
}

/// The cards listed for a snapshot, a shelf and a search.
struct Listing {
    made: u64,
    shelf: Shelf,
    searched: String,
    cards: Arc<[Card]>,
}

/// A card: the kind it arms, and why it can't be armed when its file doesn't load.
#[derive(Clone)]
pub struct Card {
    pub armed: Armed,
    pub refused: Option<String>,
}

/// The hotbar of the open game.
pub fn hotbar(editor: &Editor) -> Hotbar {
    hotbar_key(editor)
        .and_then(|key| editor.settings.hotbars.get(&key).cloned())
        .unwrap_or_default()
}

fn hotbar_key(editor: &Editor) -> Option<String> {
    Some(UserFolder::folder_key(&editor.project.as_ref()?.root))
}

fn change_hotbar(editor: &mut Editor, change: impl FnOnce(&mut Hotbar)) {
    let Some(key) = hotbar_key(editor) else {
        return;
    };
    let hotbar = editor.settings.hotbars.entry(key).or_default();
    let before = hotbar.clone();
    change(hotbar);
    if *hotbar != before {
        editor.save_settings();
    }
}

/// Keeps `kind` on the hotbar as the one used last.
pub fn used(editor: &mut Editor, kind: Armed) {
    change_hotbar(editor, |hotbar| hotbar.used(kind));
}

/// Pins `kind` to `slot` of the hotbar.
pub fn pin(editor: &mut Editor, slot: usize, kind: Armed) {
    change_hotbar(editor, |hotbar| hotbar.pin(slot, kind));
}

/// Arms `kind` in the view at `view_key`.
pub fn arm(editor: &mut Editor, view_key: &str, kind: Armed) {
    let view = editor.views.area.view_mut(view_key);
    view.cancel_gesture();
    view.drawing.arm(kind);
}

/// How many of its cards' pictures the catalogue decodes in one frame: each is decoded whole,
/// which takes a picture the size of a terrain's several milliseconds.
const PICTURES_DECODED_PER_FRAME: u32 = 1;

pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let armed = editor.views.area.view(view_key).drawing.armed().cloned();
    let (shelf, needle, confirmed) = bar(editor, ui, view_key);
    let cards = listed(editor, view_key, snapshot, shelf, &needle);
    let mut decodes = PICTURES_DECODED_PER_FRAME;
    ui.add_space(4.0);
    let mut picked: Option<Armed> = None;
    let mut made: Option<&'static str> = None;
    let hotbar_room = 34.0;
    let room = (ui.available_height() - hotbar_room).max(48.0);
    ui.allocate_ui(Vec2::new(ui.available_width(), room), |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        let per_row = (((width + GAP) / (CARD.x + GAP)).floor() as usize).max(1);
        let new: &[&'static str] = if needle.is_empty() {
            shelf.tables()
        } else {
            &[]
        };
        let count = cards.len() + new.len();
        egui::ScrollArea::vertical()
            .id_salt((view_key, "catalogue"))
            .show_rows(ui, CARD.y, count.div_ceil(per_row), |ui, shown| {
                for row in shown {
                    ui.horizontal(|ui| {
                        for at in row * per_row..((row + 1) * per_row).min(count) {
                            match cards.get(at) {
                                Some(card) => {
                                    let lit = armed.as_ref() == Some(&card.armed);
                                    let response =
                                        show_card(editor, ui, snapshot, card, lit, &mut decodes);
                                    shown::catalogue(ui.ctx(), |shown| {
                                        shown.cards.push(ShownCard {
                                            kind: card.armed.key(),
                                            name: card.armed.name(),
                                            rect: response.rect,
                                            armed: lit,
                                            refused: card.refused.clone(),
                                        });
                                    });
                                    if response.clicked() && card.refused.is_none() {
                                        picked = Some(card.armed.clone());
                                    }
                                }
                                None => {
                                    let table = new[at - cards.len()];
                                    if new_card(ui, table).clicked() {
                                        made = Some(table);
                                    }
                                }
                            }
                        }
                    });
                }
            });
        if cards.is_empty() {
            let said = if needle.is_empty() {
                shelf.says()
            } else {
                "No kind on any shelf matches."
            };
            ui.label(theme::muted(said).size(12.5));
        }
    });
    if confirmed && let Some(first) = cards.iter().find(|card| card.refused.is_none()) {
        picked = Some(first.armed.clone());
    }
    if let Some(slot) = show_hotbar(editor, ui, armed.as_ref()) {
        picked = Some(slot);
    }
    if let Some(kind) = picked {
        arm(editor, view_key, kind);
    }
    if let Some(table) = made {
        make(editor, view_key, snapshot, table);
    }
}

/// The shelves as chips and the search across them: the shelf picked, what is searched for, and
/// whether the search was just confirmed.
fn bar(editor: &mut Editor, ui: &mut Ui, view_key: &str) -> (Shelf, String, bool) {
    let armed_shelf = editor
        .views
        .area
        .view(view_key)
        .drawing
        .armed()
        .and_then(Armed::shelf);
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    let mut confirmed = false;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        for &shelf in Shelf::VARIANTS {
            let response = ui::chip::mode(ui, shelf.as_ref(), catalogue.shelf == shelf);
            shown::catalogue(ui.ctx(), |shown| {
                shown.shelves.push((shelf.into(), response.rect));
            });
            if armed_shelf == Some(shelf) {
                let under = response.rect.left_bottom() + Vec2::new(4.0, 2.0);
                ui.painter().line_segment(
                    [under, under + Vec2::new(response.rect.width() - 8.0, 0.0)],
                    EStroke::new(2.0, theme::ACCENT),
                );
            }
            if response.clicked() {
                catalogue.shelf = shelf;
                catalogue.search.clear();
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.scope(|ui| {
                ui.set_width(220.0);
                let key = EditorKey::SearchCatalogue.cap();
                let response = ui
                    .push_id((view_key, "catalogue search"), |ui| {
                        input::search(ui, &mut catalogue.search, "Search every shelf", Some(&key))
                    })
                    .inner;
                confirmed = !catalogue.search.is_empty()
                    && response.lost_focus()
                    && ui.input(|input| EditorKey::Confirm.pressed(input));
                shown::catalogue(ui.ctx(), |shown| shown.search = response.rect);
                if std::mem::take(&mut catalogue.focus_search) {
                    response.request_focus();
                }
            });
        });
    });
    let shelf = catalogue.shelf;
    shown::catalogue(ui.ctx(), |shown| shown.shelf = shelf.into());
    (shelf, catalogue.search.to_lowercase(), confirmed)
}

/// The cards of `shelf`, or of every shelf when something is searched for: the brushes and the
/// plain kinds first, then the game's files nearest the bundle's folder first. Worked out again
/// only when the snapshot, the shelf or the search changes.
fn listed(
    editor: &mut Editor,
    view_key: &str,
    snapshot: &AreaSnapshot,
    shelf: Shelf,
    needle: &str,
) -> Arc<[Card]> {
    let catalogue = &mut editor.views.area.view_mut(view_key).catalogue;
    if let Some(listing) = &catalogue.listed
        && listing.made == snapshot.made
        && listing.shelf == shelf
        && listing.searched == needle
    {
        return listing.cards.clone();
    }
    let shelves: &[Shelf] = if needle.is_empty() {
        std::slice::from_ref(&shelf)
    } else {
        Shelf::VARIANTS
    };
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(needle);
    let mut cards = Vec::new();
    for &shelf in shelves {
        if shelf == Shelf::Land {
            cards.extend(
                GroundBrush::VARIANTS
                    .iter()
                    .map(|brush| Armed::Brush(*brush))
                    .filter(|armed| matches(&armed.name()))
                    .map(|armed| Card {
                        armed,
                        refused: None,
                    }),
            );
        }
        cards.extend(
            PlainKind::VARIANTS
                .iter()
                .filter(|plain| plain.shelf() == shelf && matches(plain.title()))
                .map(|plain| Card {
                    armed: Armed::Plain(*plain),
                    refused: None,
                }),
        );
        let mut files: Vec<(usize, String)> = shelf
            .tables()
            .iter()
            .flat_map(|table| paths_of(&snapshot.reader, table).iter())
            .filter(|path| matches(path))
            .filter(|path| on_shelf(snapshot, shelf, path))
            .map(|path| (folders_apart(&snapshot.bundle, path), path.clone()))
            .collect();
        files.sort();
        cards.extend(files.into_iter().map(|(_, path)| {
            let refused = (!loads(snapshot, &path))
                .then(|| format!("{} doesn't load; Output says why", file_title(&path)));
            Card {
                armed: Armed::File(path),
                refused,
            }
        }));
    }
    let cards: Arc<[Card]> = cards.into();
    catalogue.listed = Some(Listing {
        made: snapshot.made,
        shelf,
        searched: needle.to_owned(),
        cards: cards.clone(),
    });
    cards
}

/// Whether the file at `path` sits on `shelf`: a prop that is an opening sits with what is
/// built, every other with the things.
fn on_shelf(snapshot: &AreaSnapshot, shelf: Shelf, path: &str) -> bool {
    if table_of(path) != Some(PropDef::TABLE) {
        return true;
    }
    let opening = snapshot
        .content
        .by_path::<PropDef>(path)
        .is_some_and(|prop| prop.get(&snapshot.content).opening.is_some());
    opening == (shelf == Shelf::Build)
}

/// Whether the file at `path` loads in the game the snapshot shows.
fn loads(snapshot: &AreaSnapshot, path: &str) -> bool {
    let content = &snapshot.content;
    let loaded = |table: &str| -> bool {
        match table {
            PropDef::TABLE => content.by_path::<PropDef>(path).is_some(),
            StrewDef::TABLE => content.by_path::<StrewDef>(path).is_some(),
            BlueprintDef::TABLE => content.by_path::<BlueprintDef>(path).is_some(),
            TerrainDef::TABLE => content.by_path::<TerrainDef>(path).is_some(),
            LandDef::TABLE => content.by_path::<LandDef>(path).is_some(),
            LandNamesDef::TABLE => content.by_path::<LandNamesDef>(path).is_some(),
            LiquidDef::TABLE => content.by_path::<LiquidDef>(path).is_some(),
            WayDef::TABLE => content.by_path::<WayDef>(path).is_some(),
            WallDef::TABLE => content.by_path::<WallDef>(path).is_some(),
            FloorDef::TABLE => content.by_path::<FloorDef>(path).is_some(),
            RoofDef::TABLE => content.by_path::<RoofDef>(path).is_some(),
            BuildingStyleDef::TABLE => content.by_path::<BuildingStyleDef>(path).is_some(),
            ClimbDef::TABLE => content.by_path::<ClimbDef>(path).is_some(),
            PopulationDef::TABLE => content.by_path::<PopulationDef>(path).is_some(),
            NpcDef::TABLE => content.by_path::<NpcDef>(path).is_some(),
            ClimateDef::TABLE => content.by_path::<ClimateDef>(path).is_some(),
            LightingDef::TABLE => content.by_path::<LightingDef>(path).is_some(),
            SoundscapeDef::TABLE => content.by_path::<SoundscapeDef>(path).is_some(),
            ScriptDef::TABLE => content.by_path::<ScriptDef>(path).is_some(),
            _ => false,
        }
    };
    table_of(path).is_some_and(loaded)
}

/// The paths of the game's files of `table`.
fn paths_of<'r>(reader: &'r FolderReader, table: &str) -> &'r [String] {
    match table {
        PropDef::TABLE => reader.paths_of::<PropDef>(),
        StrewDef::TABLE => reader.paths_of::<StrewDef>(),
        BlueprintDef::TABLE => reader.paths_of::<BlueprintDef>(),
        TerrainDef::TABLE => reader.paths_of::<TerrainDef>(),
        LandDef::TABLE => reader.paths_of::<LandDef>(),
        LandNamesDef::TABLE => reader.paths_of::<LandNamesDef>(),
        LiquidDef::TABLE => reader.paths_of::<LiquidDef>(),
        WayDef::TABLE => reader.paths_of::<WayDef>(),
        WallDef::TABLE => reader.paths_of::<WallDef>(),
        FloorDef::TABLE => reader.paths_of::<FloorDef>(),
        RoofDef::TABLE => reader.paths_of::<RoofDef>(),
        BuildingStyleDef::TABLE => reader.paths_of::<BuildingStyleDef>(),
        ClimbDef::TABLE => reader.paths_of::<ClimbDef>(),
        PopulationDef::TABLE => reader.paths_of::<PopulationDef>(),
        NpcDef::TABLE => reader.paths_of::<NpcDef>(),
        ClimateDef::TABLE => reader.paths_of::<ClimateDef>(),
        LightingDef::TABLE => reader.paths_of::<LightingDef>(),
        SoundscapeDef::TABLE => reader.paths_of::<SoundscapeDef>(),
        ScriptDef::TABLE => reader.paths_of::<ScriptDef>(),
        _ => &[],
    }
}

/// A kind's card: its picture over its name, outlined when it is the armed one, and struck
/// with the reason when its file doesn't load.
fn show_card(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    card: &Card,
    lit: bool,
    decodes: &mut u32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(CARD, egui::Sense::click());
    let name = card.armed.name();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, card.refused.is_none(), lit, &name)
    });
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::RAISED);
    let stroke = if lit {
        EStroke::new(2.0, theme::ACCENT)
    } else if response.hovered() && card.refused.is_none() {
        EStroke::new(1.0, theme::TEXT)
    } else {
        EStroke::new(1.0, theme::BORDER)
    };
    painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    let art = ERect::from_min_size(
        rect.min + Vec2::new(8.0, 6.0),
        Vec2::new(CARD.x - 16.0, CARD.x - 16.0),
    );
    art_of(editor, ui, snapshot, &card.armed, art, decodes);
    let ink = if card.refused.is_some() {
        theme::DANGER
    } else {
        theme::TEXT
    };
    painter.text(
        egui::Pos2::new(rect.center().x, rect.max.y - 11.0),
        egui::Align2::CENTER_CENTER,
        &name,
        egui::FontId::proportional(11.0),
        ink,
    );
    match (&card.refused, &card.armed) {
        (Some(why), _) => {
            painter.line_segment(
                [art.left_top(), art.right_bottom()],
                EStroke::new(1.5, theme::DANGER),
            );
            response.on_hover_text(why)
        }
        (None, Armed::File(path)) => response.on_hover_text(path),
        (None, Armed::Plain(plain)) => response.on_hover_text(plain.says()),
        (None, Armed::Brush(_)) => response,
    }
}

/// A kind's picture: a prop's thumbnail, a terrain's picture, else the icon of what it is, which
/// also stands in for a picture until one of the frame's `decodes` is left to decode it with.
fn art_of(
    editor: &mut Editor,
    ui: &mut Ui,
    snapshot: &AreaSnapshot,
    armed: &Armed,
    art: ERect,
    decodes: &mut u32,
) {
    let painter = ui.painter_at(art);
    let table = match armed {
        Armed::File(path) => table_of(path),
        Armed::Brush(_) => Some(TerrainDef::TABLE),
        Armed::Plain(_) => None,
    };
    if let Armed::File(path) = armed {
        let pictured = match table {
            Some(PropDef::TABLE) => editor.form.prop_thumbnails.thumbnail(path),
            Some(TerrainDef::TABLE) => snapshot
                .content
                .by_path::<TerrainDef>(path)
                .and_then(|terrain| terrain.get(&snapshot.content).picture.as_ref())
                .and_then(|picture| editor.thumb_within(ui.ctx(), &picture.image.path(), decodes))
                .map(|thumb| thumb.texture.id()),
            _ => None,
        };
        if let Some(texture) = pictured {
            painter.image(texture, art, crate::thumbs::FULL_UV, egui::Color32::WHITE);
            return;
        }
        if table == Some(PropDef::TABLE) {
            ui.ctx().request_repaint();
        }
    }
    painter.rect_filled(art, 3.0, theme::INPUT);
    if let Armed::Brush(brush) = armed {
        let mark = match brush {
            GroundBrush::Raise => Mark::Raise,
            GroundBrush::Level => Mark::Minus,
            GroundBrush::Smooth => Mark::Paint,
        };
        mark.paint(&painter, art.shrink(art.width() * 0.3), theme::TEXT);
        return;
    }
    let icon = match (armed, table) {
        (Armed::Plain(plain), _) => icons::of_table(plain.icon_table()),
        (_, Some(table)) => icons::of_table(table),
        _ => return,
    };
    icon.paint(&painter, art.shrink(art.width() * 0.25), IconTone::Normal);
}

/// The card that makes a new kind of `table` and opens it.
fn new_card(ui: &mut Ui, table: &'static str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(CARD, egui::Sense::click());
    let said = format!("New {}", table.replace('_', " "));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
    let painter = ui.painter_at(rect);
    let stroke = if response.hovered() {
        EStroke::new(1.0, theme::TEXT)
    } else {
        EStroke::new(1.0, theme::BORDER)
    };
    ui::paint::dashed_line(
        &painter,
        &[
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
            rect.left_top(),
        ],
        stroke,
        5.0,
        4.0,
    );
    painter.text(
        rect.center() - Vec2::new(0.0, 10.0),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(22.0),
        theme::MUTED,
    );
    painter.text(
        egui::Pos2::new(rect.center().x, rect.max.y - 11.0),
        egui::Align2::CENTER_CENTER,
        &said,
        egui::FontId::proportional(11.0),
        theme::MUTED,
    );
    response
}

/// Makes a new kind of `table` beside the view's bundle through its type's own `fresh`, opens
/// it and arms it.
fn make(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot, table: &str) {
    match crate::rows::new_file(editor, parent_of(&snapshot.bundle), table) {
        Ok(path) => {
            editor.open_path(&path);
            arm(editor, view_key, Armed::File(path));
        }
        Err(why) => editor.toast(why),
    }
}

/// The hotbar: nine slots, each armed by its digit. Gives the kind of a slot clicked.
fn show_hotbar(editor: &mut Editor, ui: &mut Ui, armed: Option<&Armed>) -> Option<Armed> {
    let hotbar = hotbar(editor);
    let mut picked = None;
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(theme::muted("Hotbar").size(11.5));
        if hotbar.is_empty() {
            ui.label(
                theme::muted(format!(
                    "fills with the kinds you use · a digit arms a slot · {} with a digit pins the armed kind there",
                    EditorKey::ToggleSelection.name()
                ))
                .size(11.5),
            );
            return;
        }
        for slot in 0..SLOTS {
            let held = hotbar.slot(slot);
            let name = held.map_or_else(|| "·".to_owned(), Armed::name);
            let lit = held.is_some() && held == armed;
            let said = format!("{} {name}", slot + 1);
            let chip = ui::chip::mode(ui, said, lit);
            let chip = match held {
                Some(_) if hotbar.pinned(slot) => chip.on_hover_text("pinned"),
                _ => chip,
            };
            let Some(kind) = held else {
                continue;
            };
            shown::catalogue(ui.ctx(), |shown| {
                shown.hotbar.push(ShownSlot {
                    digit: slot as u8 + 1,
                    kind: kind.key(),
                    pinned: hotbar.pinned(slot),
                    armed: lit,
                    rect: chip.rect,
                });
            });
            if chip.clicked() {
                picked = Some(kind.clone());
            }
        }
    });
    picked
}

/// The keys of the catalogue over the stage: a digit arms a hotbar slot, with the pin key held
/// it pins the armed kind there, and the search key puts the cursor in the search.
pub fn keys(editor: &mut Editor, input: &egui::InputState, view_key: &str) {
    if EditorKey::SearchCatalogue.pressed(input) {
        editor.bottom_tab = crate::app::BottomTab::Catalogue;
        editor.views.area.view_mut(view_key).catalogue.focus_search = true;
    }
    let Some(slot) = EditorKey::Pick.digit(input) else {
        return;
    };
    if EditorKey::ToggleSelection.held(input) {
        if let Some(armed) = editor.views.area.view(view_key).drawing.armed().cloned() {
            pin(editor, slot, armed);
        }
    } else if let Some(kind) = hotbar(editor).slot(slot).cloned() {
        arm(editor, view_key, kind);
    }
}

/// How many folders up from `here` the path of `there` branches off: 0 for a file beside it.
fn folders_apart(here: &str, there: &str) -> usize {
    let folders = |path: &str| -> Vec<String> {
        parent_of(path)
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (here, there) = (folders(here), folders(there));
    let shared = here.iter().zip(&there).take_while(|(a, b)| a == b).count();
    here.len() - shared
}

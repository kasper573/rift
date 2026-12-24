//! The item view: its fields, beside the item as the player sees it, in a slot and on its card, or
//! as it is held, worn or lies on the ground.

mod grip;
mod propose;
pub(crate) mod terms;
pub mod wield;
pub mod worn;

use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::systems::area::{Picture, Pictured};
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::card::CardLook;
use engine::systems::item::{self, CARD_SIZE, ICON_SIZE, ItemDef, Wear, widget};
use engine::systems::messages;
use engine::systems::probe::EditorRegion;
use ui::egui::{self, Sense, Ui, Vec2};
use ui::field::{self, Choice};
use ui::{face, sheet, theme};

use super::area::camera;
use super::stage::{self, StagePicture};
use crate::app::Editor;
use crate::row_form;
use crate::shell;
use crate::thumbs::ProjectImages;
use crate::views::not_shown;

pub struct ItemView {
    pub page: ItemPage,
    pub camera: camera::OrbitCamera,
    picture: StagePicture,
    pub wield: wield::WieldView,
    pub worn: worn::WornView,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemPage {
    #[default]
    Card,
    InTheHand,
}

const PAGES: [ItemPage; 2] = [ItemPage::Card, ItemPage::InTheHand];

impl ItemPage {
    fn label(self) -> &'static str {
        match self {
            ItemPage::Card => "Card",
            ItemPage::InTheHand => "In the hand",
        }
    }
}

/// A picture the item names, with the size the game draws it at and the size it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureCheck {
    pub field: &'static str,
    pub path: String,
    pub wanted: (u32, u32),
    pub size: Option<(u32, u32)>,
}

impl PictureCheck {
    pub fn fits(&self) -> bool {
        self.size == Some(self.wanted)
    }
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, ItemDef::TABLE, key);
    let Some(row) = super::read_beside::<ItemDef>(editor, ui, key) else {
        return;
    };
    ensure_view(editor, key);
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            shell::region(ui, EditorRegion::Preview, ui.max_rect());
            let page = editor.views.item.view_mut(key).page;
            let choices = PAGES.map(|page| Choice {
                title: page.label(),
                about: None,
            });
            let picked = sheet::section_with(ui, "Preview", |ui| {
                let now = PAGES.iter().position(|known| *known == page);
                field::sides(ui, "Preview", &choices, now).1
            });
            if let Some(picked) = picked {
                editor.views.item.view_mut(key).page = PAGES[picked];
            }
            ui.add_space(4.0);
            match page {
                ItemPage::Card => {
                    egui::ScrollArea::vertical()
                        .id_salt(("item", key))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            shown(editor, ui, key);
                            unfit(editor, ui, key);
                        });
                }
                ItemPage::InTheHand => in_the_hand(editor, ui, key, &row),
            }
        });
}

/// The item on whoever holds or wears it, or as it lies on the ground where it is for neither.
fn in_the_hand(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
    if look_path(editor, row).is_none() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(theme::strong("No look yet"));
            ui.label(face::small("Choose a prop under Look."));
        });
        return;
    }
    let category = category_of(editor, row);
    let wear = (category.as_deref()).and_then(|category| row.wear_as(category));
    match wear {
        Some(Wear::Held { .. } | Wear::Tool { .. }) => wield::show(editor, ui, key, row),
        Some(Wear::Worn { looks, .. }) if !looks.is_empty() => worn::show(editor, ui, key),
        _ => {
            let size = Vec2::new(ui.available_width(), ui.available_height().max(200.0));
            drop_strip(editor, ui, key, row, size);
        }
    }
}

/// The pictures of the item that aren't the size the game draws them at.
fn unfit(editor: &mut Editor, ui: &mut Ui, key: &str) {
    for check in pictures(editor, key).iter().filter(|check| !check.fits()) {
        let (wide, high) = check.wanted;
        let said = match check.size {
            Some((width, height)) => format!(
                "Its {} is {width} × {height}: the game draws it at {wide} × {high}",
                check.field
            ),
            None => format!("Its {} doesn't read as a picture", check.field),
        };
        ui.add_space(6.0);
        field::refusal(ui, &said);
    }
}

/// What the game draws of the item: its icon in a slot and its card.
fn shown(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let ctx = ui.ctx().clone();
    let Some(content) = editor.loaded() else {
        not_shown(editor, ui, key);
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
        not_shown(editor, ui, key);
        return;
    };
    let Editor { project, form, .. } = &mut *editor;
    let mut images = ProjectImages {
        ctx: &ctx,
        files: &project.as_ref().expect("a project").files,
        thumbnails: &mut form.thumbnails,
    };
    let beside = ui.available_width() >= ui::card::WIDTH + SLOT_ROOM;
    let layout = if beside {
        egui::Layout::left_to_right(egui::Align::Min)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    ui.with_layout(layout, |ui| {
        ui.vertical(|ui| {
            widget::shown_slot(
                ui,
                &mut images,
                &content,
                item.get(&content).rarity,
                Some(item),
            );
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            let look = CardLook {
                closable: false,
                ..CardLook::PINNED
            };
            let band = item.category(&content).named(&messages::of(&content).item);
            let style = item::card::style_of(&content, item);
            let face = item::card::face_of(&content, &mut images, item, look, &band, &style);
            face.show(ui, |ui, plate| {
                item::card::summary(ui, &content, item, plate);
                item::card::details(ui, &content, item, |_| None);
                item::card::grant_lines(ui, &mut images, &content, item, plate);
            });
        });
    });
}

/// What the item's slot takes beside its card, with the room between them.
const SLOT_ROOM: f32 = 64.0;

/// The item's look on the stage, as it lies when dropped.
fn drop_strip(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef, size: Vec2) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::CANVAS);
    let Some(picture) = picture(editor, key, row) else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "pick a prop for the look to see it dropped",
            egui::FontId::proportional(13.0),
            theme::MUTED,
        );
        return;
    };
    let view_key = format!("item:{key}");
    stage::show_picture(editor, ui, &painter, rect, &view_key);
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let view = editor.views.item.view_mut(key);
    let busy = camera::navigate(
        ui,
        &response,
        &mut view.camera,
        rect.height(),
        camera::STAGE_FARTHEST,
    );
    if busy && response.dragged_by(egui::PointerButton::Secondary) {
        editor.views.toggles.turning = false;
    }
    if editor.views.toggles.turning {
        stage::spin(&mut view.camera, dt);
        ui.ctx().request_repaint();
    }
    let camera = view.camera;
    let shot = stage::StageShot {
        camera,
        picture,
        cast: Vec::new(),
        effect: None,
        prop: None,
        lit: stage::StageLight::default(),
    };
    stage::request(editor, ui, &view_key, rect, shot);
}

/// The item's icon and card against the sizes the game draws them at.
pub fn pictures(editor: &mut Editor, key: &str) -> Vec<PictureCheck> {
    let Some(Ok(row)) = editor.read::<ItemDef>(key) else {
        return Vec::new();
    };
    let Editor { project, form, .. } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return Vec::new();
    };
    let files = &project.files;
    let card = row
        .card
        .as_ref()
        .map(|card| ("card", card.as_str(), CARD_SIZE));
    [Some(("picture", row.icon.as_str(), ICON_SIZE)), card]
        .into_iter()
        .flatten()
        .map(|(field, path, wanted)| PictureCheck {
            field,
            path: path.to_owned(),
            wanted,
            size: form
                .thumbnails
                .dimensions(files, path)
                .map(|[width, height]| (width, height)),
        })
        .collect()
}

pub fn ensure_view(editor: &mut Editor, key: &str) {
    if editor.views.item.contains(key) {
        return;
    }
    let radius = editor
        .read::<ItemDef>(key)
        .and_then(Result::ok)
        .and_then(|row| look_path(editor, &row))
        .and_then(|look| {
            let project = editor.project.as_ref()?;
            let content = project.content.as_ref()?;
            let prop = content.by_path::<engine::systems::area::prop::PropDef>(&look)?;
            let info = prop.get(content).info(content)?;
            Some((info.bounds.max - info.bounds.min).length() / 2.0)
        })
        .unwrap_or(0.5);
    editor.views.item.insert(
        key,
        ItemView {
            page: ItemPage::default(),
            camera: stage::framing(f64::from(radius.max(0.4))),
            picture: StagePicture::default(),
            wield: wield::WieldView::default(),
            worn: worn::WornView::default(),
        },
    );
}

/// The path of the prop the item looks like, when it loads.
fn look_path(editor: &Editor, row: &ItemDef) -> Option<String> {
    let category = category_of(editor, row);
    let look = row.look_as(category.as_deref())?;
    Some(editor.reader()?.path_of(look)?.to_owned())
}

/// The category the item is of, as the files stand now.
fn category_of(editor: &Editor, row: &ItemDef) -> Option<Arc<EquipmentCategoryDef>> {
    editor.project.as_ref()?.read_id(row.category.equipment()?)
}

fn picture(editor: &mut Editor, key: &str, row: &ItemDef) -> Option<Arc<Picture>> {
    let project = editor.project.as_ref()?;
    let content = project.content.clone()?;
    let generation = project.generation;
    let look = look_path(editor, row)?;
    let prop = content.by_path::<engine::systems::area::prop::PropDef>(&look)?;
    ensure_view(editor, key);
    editor
        .views
        .item
        .view_mut(key)
        .picture
        .of(&content, generation, Pictured::Prop(prop))
}

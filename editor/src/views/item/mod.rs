//! The item view: its fields, beside the item as the player sees it, in a slot and on its card, or
//! as it is held, worn or lies on the ground.

mod grip;
mod propose;
pub(crate) mod terms;
pub mod wield;
pub mod worn;

use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::systems::area::Pictured;
use engine::systems::area::prop::PropDef;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::card::CardLook;
use engine::systems::item::{self, CARD_SIZE, ICON_SIZE, ItemDef, Wear, widget};
use engine::systems::messages;
use ui::egui::{self, Ui, Vec2};
use ui::field;
use ui::space;

use super::stage::{self, StageState};
use crate::app::Editor;
use crate::does::run;
use crate::row_form;
use crate::shell;
use crate::thumbs::ProjectImages;
use crate::views::not_shown;
use crate::views::preview_face::PreviewFace;

pub struct ItemView {
    pub page: PreviewFace,
    dropped: StageState,
    pub wield: wield::WieldView,
    pub worn: worn::WornView,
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
            let mut page = editor.views.item.view_mut(key).page;
            // One with no look has no model to show.
            if look_path(editor, &row).is_some() {
                page.heading(ui);
            } else {
                shell::preview_heading(ui);
                page = PreviewFace::Card;
            }
            editor.views.item.view_mut(key).page = page;
            space::group(ui);
            run::player_at_foot(editor, ui, ItemDef::TABLE, key);
            let size = ui.available_size();
            run::seen(
                editor,
                ui,
                (ItemDef::TABLE, key),
                size,
                |editor, ui| match page {
                    PreviewFace::Card => {
                        egui::ScrollArea::vertical()
                            .id_salt(("item", key))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                shown(editor, ui, key);
                                unfit(editor, ui, key);
                            });
                    }
                    PreviewFace::Model => model(editor, ui, key, &row),
                },
            );
        });
}

/// The item on whoever holds or wears it, or as it lies on the ground where it is for neither.
fn model(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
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
        space::group(ui);
        field::refusal(ui, &said);
    }
}

/// What the game draws of the item: its icon in a slot and its card.
fn shown(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let ctx = ui.ctx().clone();
    let Some(content) = editor.loaded() else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, key, size);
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
    let look = editor.loaded().and_then(|content| {
        let look = look_path(editor, row)?;
        content.by_path::<PropDef>(&look)
    });
    let Some(look) = look else {
        not_shown(editor, ui, key, size);
        return;
    };
    let mut state = std::mem::take(&mut editor.views.item.view_mut(key).dropped);
    let view_key = format!("item:{key}");
    let on = Pictured::Prop(look);
    let turntable = stage::turntable(editor, ui, &view_key, size, &mut state, on);
    editor.views.item.view_mut(key).dropped = state;
    if let Some(turntable) = turntable {
        turntable.stand(editor, ui, Vec::new(), stage::StageLight::default());
    }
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
    let art = row.art.as_ref().map(|art| ("art", art.as_str(), CARD_SIZE));
    [Some(("picture", row.icon.as_str(), ICON_SIZE)), art]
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
            let prop = content.by_path::<PropDef>(&look)?;
            let info = prop.get(content).info(content)?;
            Some((info.bounds.max - info.bounds.min).length() / 2.0)
        })
        .unwrap_or(0.5);
    editor.views.item.insert(
        key,
        ItemView {
            page: PreviewFace::Card,
            dropped: StageState::framing(f64::from(radius.max(0.4))),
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

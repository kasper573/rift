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
use ui::{panel, space};

use super::stage::{self, StageState};
use crate::app::Editor;
use crate::does::run;
use crate::row_form::{self, preview};
use crate::shell;
use crate::thumbs::ProjectImages;
use crate::views::not_shown;
use crate::views::options;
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
    panel::scrolled(ui, |ui| {
        // One with no look has no model to show.
        if look_path(editor, &row).is_none() {
            shell::preview_heading(ui);
            does_alone(editor, ui, key);
            return;
        }
        let page = &mut editor.views.item.view_mut(key).page;
        page.heading(ui);
        match page {
            PreviewFace::Card => card(editor, ui, key),
            PreviewFace::Model => modelled(editor, ui, key, &row),
        }
    });
}

/// The item's card, or what an item without a look does.
fn does_alone(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let of = (ItemDef::TABLE, key);
    let size = options::stage_size(ui);
    run::seen(editor, ui, of, size, |editor, ui| card(editor, ui, key));
    let playing = run::is_playing(editor, ui, of.0, key);
    if run::does_anything(editor, ui, of.0, key) {
        options::play_or_pause(editor, ui, key, playing);
    }
    run::rows(
        editor,
        ui,
        of,
        &[((), preview::ITS_CARD.to_owned())],
        &mut (),
    );
    if playing {
        options::lights(editor, ui);
    }
    run::words(editor, ui, of.0, key);
}

fn card(editor: &mut Editor, ui: &mut Ui, key: &str) {
    shown(editor, ui, key);
    unfit(editor, ui, key);
}

/// The item held, worn or on the ground, or what it does.
fn modelled(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
    let of = (ItemDef::TABLE, key);
    let size = options::stage_size(ui);
    run::seen(editor, ui, of, size, |editor, ui| {
        model(editor, ui, key, row, size);
    });
    let playing = run::is_playing(editor, ui, of.0, key);
    let worn = worn_as(editor, row);
    if worn == WornAs::Held {
        options::play_or_pause(editor, ui, key, true);
        let motions = wield::motions(editor, key, row);
        let mut motion = editor.views.item.view_mut(key).wield.shown.clone();
        run::rows(editor, ui, of, &motions, &mut motion);
        editor.views.item.view_mut(key).wield.show(motion);
        if !playing {
            wield::options(editor, ui, key, row);
        }
    } else {
        if run::does_anything(editor, ui, of.0, key) {
            options::play_or_pause(editor, ui, key, playing);
        }
        run::rows(editor, ui, of, &[((), "the item".to_owned())], &mut ());
    }
    options::lights(editor, ui);
    run::words(editor, ui, of.0, key);
    if worn == WornAs::Worn && !playing {
        worn::laid_over(editor, ui, key);
    }
}

/// How an item is worn, which its preview shows it by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WornAs {
    Held,
    Worn,
    Neither,
}

fn worn_as(editor: &Editor, row: &ItemDef) -> WornAs {
    let category = category_of(editor, row);
    let wear = (category.as_deref()).and_then(|category| row.wear_as(category));
    match wear {
        Some(Wear::Held { .. } | Wear::Tool { .. }) => WornAs::Held,
        Some(Wear::Worn { looks, .. }) if !looks.is_empty() => WornAs::Worn,
        _ => WornAs::Neither,
    }
}

/// The item on whoever holds or wears it, or as it lies on the ground where it is for neither.
fn model(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef, size: Vec2) {
    match worn_as(editor, row) {
        WornAs::Held => wield::show(editor, ui, key, row, size),
        WornAs::Worn => worn::show(editor, ui, key, size),
        WornAs::Neither => drop_strip(editor, ui, key, row, size),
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
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
        let size = crate::views::options::stage_size(ui);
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
        let lit = options::light(editor, turntable.canvas.area());
        turntable.stand(editor, ui, Vec::new(), lit);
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

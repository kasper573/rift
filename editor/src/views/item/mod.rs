//! The item view: the item as the player sees it, in a slot and on its card, its look lying on
//! the stage as a drop, how a held item is wielded, and whether its pictures are the sizes the game
//! draws.

pub mod wield;
pub mod worn;

use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::core::content::media::GltfInfos;
use engine::systems::area::{Picture, Pictured};
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::card::{self as item_card, CardLook};
use engine::systems::item::{self, CARD_SIZE, ICON_SIZE, ItemDef, Wear, widget};
use engine::systems::messages;
use engine::systems::probe::EditorRegion;
use ui::egui::{self, Sense, Ui, Vec2};
use ui::face;
use ui::{chip, form, panel, sheet, theme};

use super::area::camera;
use super::stage::{self, StagePicture, StageToggle};
use crate::app::Editor;
use crate::row_form;
use crate::shell;
use crate::tabs::shown_path;
use crate::thumbs::ProjectImages;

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
    Look,
    Wield,
    Worn,
}

impl ItemPage {
    fn label(self) -> &'static str {
        match self {
            ItemPage::Card => "card",
            ItemPage::Look => "look",
            ItemPage::Wield => "wield",
            ItemPage::Worn => "worn",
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
    let category = category_of(editor, &row);
    let wear = category
        .as_deref()
        .and_then(|category| row.wear_as(category));
    let kind = kind_word(editor, key);
    let pages: &[ItemPage] = match wear {
        Some(Wear::Held { .. } | Wear::Tool { .. }) => {
            &[ItemPage::Card, ItemPage::Look, ItemPage::Wield]
        }
        Some(Wear::Worn { .. }) => &[ItemPage::Card, ItemPage::Look, ItemPage::Worn],
        None => &[ItemPage::Card, ItemPage::Look],
    };
    let page = Some(editor.views.item.view_mut(key).page)
        .filter(|page| pages.contains(page))
        .unwrap_or_default();
    // The card is what the page is looked at for, so what is told of the item stands under it.
    if page != ItemPage::Card {
        panel::told_below(ui, editor, "item", |editor, ui| {
            inspect(editor, ui, key, &row);
        });
    }
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            shell::region(ui, EditorRegion::Preview, ui.max_rect());
            let view = editor.views.item.view_mut(key);
            let staged = match page {
                ItemPage::Card => false,
                ItemPage::Worn => view.worn.stage.is_some(),
                ItemPage::Wield | ItemPage::Look => true,
            };
            let picked = stage::bar(
                ui,
                key,
                &mut editor.views.toggles,
                if staged { &[StageToggle::Turning] } else { &[] },
                |ui| {
                    let picked = pages
                        .iter()
                        .filter(|other| chip::mode(ui, other.label(), page == **other).clicked())
                        .last()
                        .copied();
                    ui.add_space(8.0);
                    ui.label(theme::faint(kind));
                    picked
                },
            );
            if let Some(picked) = picked {
                editor.views.item.view_mut(key).page = picked;
            }
            ui.add_space(4.0);
            match page {
                ItemPage::Card => {
                    egui::ScrollArea::vertical()
                        .id_salt(("item", key))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            sheet::section(ui, "as the player sees it");
                            shown(editor, ui, key);
                            ui.add_space(12.0);
                            inspect(editor, ui, key, &row);
                        });
                }
                ItemPage::Look => {
                    sheet::section(ui, "dropped on the ground");
                    let size = Vec2::new(ui.available_width(), ui.available_height().max(200.0));
                    drop_strip(editor, ui, key, &row, size);
                }
                ItemPage::Wield => wield::show(editor, ui, key, &row),
                ItemPage::Worn => worn::show(editor, ui, key),
            }
        });
}

/// What the game draws of the item: its icon in a slot and its card.
fn shown(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let ctx = ui.ctx().clone();
    let Some(content) = editor.loaded() else {
        form::hint(ui, "The card shows once the content loads.");
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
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

fn inspect(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
    let ctx = ui.ctx().clone();
    if editor.views.item.view_mut(key).page == ItemPage::Wield
        && let Some(category) = category_of(editor, row)
        && row.wear_as(&category).and_then(Wear::grasp).is_some()
    {
        wield::inspect(editor, ui, key);
        ui.add_space(8.0);
    }
    let checks = pictures(editor, key);
    panel::titled_tile(ui, false, "Pictures", |ui| {
        for check in &checks {
            let thumb = editor.thumb(&ctx, &check.path);
            form::kv(ui, check.field, |ui| {
                ui.vertical(|ui| {
                    if let Some(thumb) = thumb {
                        let (width, height) = check.size.unwrap_or(check.wanted);
                        let scale = (ui.available_width() / width.max(1) as f32).min(2.0);
                        ui.image(egui::load::SizedTexture::new(
                            thumb.texture.id(),
                            Vec2::new(width as f32 * scale, height as f32 * scale),
                        ));
                    }
                    let (want_w, want_h) = check.wanted;
                    match check.size {
                        Some((width, height)) if check.fits() => {
                            ui.colored_label(theme::OK, format!("{width} × {height}"));
                        }
                        Some((width, height)) => {
                            ui.colored_label(
                                theme::DANGER,
                                format!("{width} × {height} · the game draws {want_w} × {want_h}"),
                            );
                        }
                        None => {
                            ui.colored_label(theme::DANGER, "does not read as a picture");
                        }
                    }
                    ui.label(theme::muted(&check.path).size(12.0));
                });
            });
        }
    });
    ui.add_space(8.0);
    panel::titled_tile(ui, false, "Look", |ui| match look_path(editor, row) {
        Some(look) => {
            ui.horizontal(|ui| {
                let side = Vec2::splat(64.0);
                match editor.form.renders.props.thumbnail(&look) {
                    Some(texture) => {
                        ui.image(egui::load::SizedTexture::new(texture, side));
                    }
                    None => {
                        let (rect, _) = ui.allocate_exact_size(side, Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, theme::INPUT);
                        ui.ctx().request_repaint();
                    }
                }
                ui.label(face::mono(shown_path(&look)).size(13.0));
            });
        }
        None => {
            ui.colored_label(theme::DANGER, "the look names no prop that loads");
        }
    });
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
    [Some(("icon", row.icon.as_str(), ICON_SIZE)), card]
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
            let model = prop.get(content).model.path();
            let info = content.built::<GltfInfos>().0.get(&model)?;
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

/// What sort of card the item has, once it loads.
fn kind_word(editor: &Editor, key: &str) -> &'static str {
    let content = editor.loaded();
    let item = content
        .as_ref()
        .and_then(|content| Some((content, content.by_path::<ItemDef>(key)?)));
    item.map_or("", |(content, item)| item_card::kind(content, item).word())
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

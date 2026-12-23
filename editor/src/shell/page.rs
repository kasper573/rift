//! The page in front: its header, what it shows, and at the foot what it says of itself while it
//! is worked on.

use std::time::Duration;

use engine::core::content::ContentFile;
use engine::core::vfx::{VfxDef, VfxShaderDef};
use engine::systems::actor::preset::ModelPresetDef;
use engine::systems::actor::skeleton::SkeletonDef;
use engine::systems::actor::stance::StanceDef;
use engine::systems::class::ClassDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::item::ItemDef;
use engine::systems::messages::Messages;
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::probe::EditorRegion;
use ui::egui::{self, Align, Layout, Ui};
use ui::glyph::{self, Mark};
use ui::{controls, ends, face, ink, panel, theme, words};

use super::{empty_page, help, play_log, preferences, problems, region};
use crate::app::Editor;
use crate::findings;
use crate::icons::IconTone;
use crate::lists;
use crate::naming;
use crate::row_form;
use crate::shown;
use crate::tabs::{EditorPage, page_in_front};
use crate::thing_menu::{self, MenuOn, ThingAction, ThingMenu};
use crate::views::{
    area, character, class, item, model, model_part, model_preset, npc, prop, recipe_book, script,
    skeleton, spreadsheet, stance, vfx,
};
use crate::widgets::VIEW_PADDING;

const HEADER: f32 = 44.0;
/// The header with a second row, which says what a new thing is as yet.
const NAMED_HEADER: f32 = 70.0;
const NEEDS: f32 = 30.0;
const FOOT: f32 = 26.0;
/// How often what is being worked on is told anew.
const RETOLD: Duration = Duration::from_millis(100);

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    region(ui, EditorRegion::Page, ui.available_rect_before_wrap());
    let Some(page) = page_in_front(editor) else {
        empty_page(ui);
        return;
    };
    if editor.project.is_none() && page.needs_game() {
        return;
    }
    editor.form.landing.end_with(ui.ctx());
    if editor.shown_page.as_ref() != Some(&page) {
        editor.form.drop_refused();
        editor.shown_page = Some(page.clone());
    }
    if !heads_itself(editor, &page) {
        header(editor, ui, &page);
        needs(editor, ui, &page);
    }
    if speaks_at_foot(&page) {
        let shown = egui::Panel::bottom("page foot")
            .exact_size(FOOT)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
            .show(ui, |ui| foot(editor, ui));
        panel::divide(ui, shown.response.rect, panel::Edge::Top);
    }
    editor.foot = Default::default();
    ui.push_id(&page, |ui| {
        if lays_itself_out(&page) {
            body(editor, ui, &page);
        } else {
            panel::scrolled_to_edges(ui, |ui| body(editor, ui, &page));
        }
    });
    if page.takes_keys() {
        keys(editor, ui, &page);
    }
}

/// Acts on the thing of the page by the keys nothing else took.
fn keys(editor: &mut Editor, ui: &Ui, page: &EditorPage) {
    if ui.ctx().text_edit_focused() || !editor.dialogs.is_empty() || editor.naming.is_some() {
        return;
    }
    let pressed = ThingAction::ON_PAGE.into_iter().find(|action| {
        let key = action.key();
        key.is_some_and(|key| ui.input_mut(|i| key.consume(i)))
    });
    if let Some((action, file)) = pressed.zip(page.file()) {
        thing_menu::act(editor, &file, action);
    }
}

/// What the page's thing lacks before the game can start, while it lacks something.
fn needs(editor: &mut Editor, ui: &mut Ui, page: &EditorPage) {
    let needs = match page {
        EditorPage::New { .. } => naming::needs(editor),
        page => page
            .row()
            .and_then(|(_, path)| findings::needs(editor, &path)),
    };
    let Some(needs) = needs else {
        return;
    };
    let shown = egui::Panel::top("page needs")
        .exact_size(NEEDS)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                glyph::show(ui, Mark::Warning, 16.0, ink::RUBRIC);
                ui.add(egui::Label::new(face::body(&needs)).truncate());
            });
        });
    panel::divide(ui, shown.response.rect, panel::Edge::Bottom);
    shown::needs(ui.ctx(), needs);
}

fn header(editor: &mut Editor, ui: &mut Ui, page: &EditorPage) {
    if naming::is_on(editor, page) {
        named_header(editor, ui, page);
        return;
    }
    let title = editor.page_title(page);
    let file = page.file().filter(|_| !page.is_default());
    let shown = egui::Panel::top("page header")
        .exact_size(HEADER)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
                page.icon().paint(ui.painter(), rect, IconTone::Normal);
                ends::show(
                    ui,
                    editor,
                    |editor, ui| {
                        ui.add(
                            egui::Label::new(theme::strong(&title).size(20.0))
                                .truncate()
                                .selectable(false),
                        )
                        .on_hover_text(file.as_deref().unwrap_or(&title));
                        if let Some(file) = &file {
                            kind_of(editor, ui, file);
                        }
                    },
                    |editor, ui| {
                        if let Some(file) = &file {
                            thing_buttons(editor, ui, file);
                        }
                    },
                );
            });
        });
    panel::divide(ui, shown.response.rect, panel::Edge::Bottom);
}

/// The header while the thing's name is typed in it.
fn named_header(editor: &mut Editor, ui: &mut Ui, page: &EditorPage) {
    let new = matches!(page, EditorPage::New { .. });
    let height = if new { NAMED_HEADER } else { HEADER };
    let shown = egui::Panel::top("page header")
        .exact_size(height)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
        .show(ui, |ui| {
            ui.add_space((HEADER - controls::CONTROL_HEIGHT) / 2.0);
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
                page.icon().paint(ui.painter(), rect, IconTone::Normal);
                naming::boxes(editor, ui);
                if !new {
                    naming::beneath(editor, ui);
                }
            });
            if new {
                ui.horizontal(|ui| {
                    ui.add_space(22.0 + ui.spacing().item_spacing.x);
                    naming::beneath(editor, ui);
                });
            }
        });
    panel::divide(ui, shown.response.rect, panel::Edge::Bottom);
}

fn kind_of(editor: &Editor, ui: &mut Ui, file: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let index = project.files.index();
    if let Some(list) = lists::list_of(&index, file) {
        ui.label(face::small_faint(list.one));
    }
}

fn thing_buttons(editor: &mut Editor, ui: &mut Ui, file: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let index = project.files.index();
    let is_content = index.is_content(file);
    let menu = ThingMenu::of(&index, file);
    let uses = if is_content {
        project.usages.of_content(file).len()
    } else {
        project.usages.of_media(file).len()
    };
    let keyed = page_in_front(editor).is_some_and(|page| page.takes_keys());
    let used = controls::button(ui, format!("Used by {}", words::thousands(uses)));
    egui::Popup::from_toggle_button_response(&used)
        .width(USES_WIDTH)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                    ui.set_width(USES_WIDTH);
                    if is_content {
                        row_form::usages::show_usages_grouped(editor, ui, file);
                    } else {
                        row_form::usages::show_asset_usages(editor, ui, file);
                    }
                });
        });
    let more = controls::tool(ui, Mark::More, "What can be done to it", true);
    let mut picked = None;
    egui::Popup::menu(&more).show(|ui| picked = menu.show(ui, MenuOn::Page { keyed }));
    if let Some(action) = picked {
        thing_menu::act(editor, file, action);
    }
}

const USES_WIDTH: f32 = 380.0;

/// Whether the page tells its keys or where the pointer is at its foot.
fn speaks_at_foot(page: &EditorPage) -> bool {
    match page {
        EditorPage::Area { .. }
        | EditorPage::Blueprint { .. }
        | EditorPage::Script(_)
        | EditorPage::Spreadsheet { .. }
        | EditorPage::Model { .. }
        | EditorPage::Prop { .. } => true,
        EditorPage::Row { table, .. } => {
            [ClassDef::TABLE, SkeletonDef::TABLE, TestCharacterDef::TABLE].contains(&table.as_str())
        }
        _ => false,
    }
}

/// What the page said of itself as it was drawn last, and what is still being made for it.
fn foot(editor: &Editor, ui: &mut Ui) {
    let working = working_on(editor);
    if working.is_some() {
        ui.ctx().request_repaint_after(RETOLD);
    }
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(working) = &working {
                ui.label(face::small_faint(working));
            }
            for said in editor.foot.right.iter().rev() {
                ui.label(face::small_faint(said));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let last = editor.foot.left.len().saturating_sub(1);
                for (index, said) in editor.foot.left.iter().enumerate() {
                    let label = egui::Label::new(face::small_faint(said));
                    if index == last && editor.foot.place.is_none() {
                        ui.add(label.truncate());
                    } else {
                        ui.add(label);
                    }
                }
                if let Some(place) = &editor.foot.place {
                    place.trail_on(ui.label(face::small_faint(&place.label)));
                }
            });
        });
    });
}

fn working_on(editor: &Editor) -> Option<String> {
    let working = editor.under_way.foremost()?;
    Some(match working.count {
        1 => working.kind.name.to_owned(),
        count => format!(
            "{} · {}",
            working.kind.name,
            words::thousands(count as usize)
        ),
    })
}

/// Whether the page is a thing's own, which has its head on it.
fn heads_itself(editor: &Editor, page: &EditorPage) -> bool {
    match page {
        EditorPage::Model { .. }
        | EditorPage::ModelPart { .. }
        | EditorPage::Prop { .. }
        | EditorPage::Rows { .. } => true,
        EditorPage::Row { table, key } if table == ClassDef::TABLE => {
            editor.views.class.page(key) == class::ClassPage::Levels
        }
        EditorPage::Row { table, .. } => ![
            SkeletonDef::TABLE,
            RecipeBookDef::TABLE,
            TestCharacterDef::TABLE,
            Messages::TABLE,
        ]
        .contains(&table.as_str()),
        _ => false,
    }
}

/// Whether the page fills the room it is given and scrolls what it wants to within it.
fn lays_itself_out(page: &EditorPage) -> bool {
    match page {
        page if page.is_default() => true,
        EditorPage::Area { .. }
        | EditorPage::Blueprint { .. }
        | EditorPage::Script(_)
        | EditorPage::Model { .. }
        | EditorPage::ModelPart { .. }
        | EditorPage::Prop { .. }
        | EditorPage::Spreadsheet { .. }
        | EditorPage::Rows { .. }
        | EditorPage::Game
        | EditorPage::Rules
        | EditorPage::Interface
        | EditorPage::Controls
        | EditorPage::PlayLog => true,
        EditorPage::Row { table, .. } => table != TestCharacterDef::TABLE,
        _ => false,
    }
}

fn body(editor: &mut Editor, ui: &mut Ui, page: &EditorPage) {
    match page {
        EditorPage::Area { key } | EditorPage::Blueprint { key } => area::show(editor, ui, key),
        EditorPage::Script(owner) => script::show(editor, ui, owner),
        EditorPage::Model { key } => model::show(editor, ui, key),
        EditorPage::ModelPart { key } => model_part::show(editor, ui, key),
        EditorPage::Prop { key } => prop::show(editor, ui, key),
        EditorPage::Spreadsheet { table } => spreadsheet::show(editor, ui, table),
        EditorPage::Interface => crate::views::interface::show(editor, ui),
        EditorPage::Row { table, key } if page.is_default() => {
            padded(ui, |ui| row_form::show_row(editor, ui, table, key));
        }
        EditorPage::Row { table, key } => row(editor, ui, table, key),
        other => padded(ui, |ui| match other {
            EditorPage::New { table } => naming::unmade(editor, ui, table),
            EditorPage::Rows { table, keys } => row_form::show_rows_tab(editor, ui, table, keys),
            EditorPage::Game => row_form::settings::show_game(editor, ui),
            EditorPage::Rules => row_form::settings::show_rules(editor, ui),
            EditorPage::Controls => crate::views::controls::show(editor, ui),
            EditorPage::Asset { path } => row_form::usages::show_asset(editor, ui, path),
            EditorPage::Problems => problems::show(editor, ui),
            EditorPage::PlayLog => play_log::show(editor, ui),
            EditorPage::EditorSettings => preferences::show(editor, ui),
            EditorPage::Help => help::show(ui),
            _ => {}
        }),
    }
}

fn row(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    match table {
        ClassDef::TABLE => class::show(editor, ui, key),
        ItemDef::TABLE => item::show(editor, ui, key),
        NpcDef::TABLE => npc::show(editor, ui, key),
        ModelPresetDef::TABLE => model_preset::show(editor, ui, key),
        SkeletonDef::TABLE => skeleton::show(editor, ui, key),
        StanceDef::TABLE => stance::show(editor, ui, key),
        RecipeBookDef::TABLE => recipe_book::show(editor, ui, key),
        TestCharacterDef::TABLE => padded(ui, |ui| character::show(editor, ui, key)),
        VfxDef::TABLE => vfx::show_vfx(editor, ui, key),
        VfxShaderDef::TABLE => vfx::show_shader(editor, ui, key),
        Messages::TABLE => crate::views::text::show(editor, ui, key),
        _ => row_form::show_row_tab(editor, ui, table, key),
    }
}

fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add(ui);
        });
}

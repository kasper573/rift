//! The head of a page: the thing's picture and name, what it is based on, what uses it and what
//! is based on it, and in words what it still needs.

use std::sync::Arc;

use engine::core::content::fields_file;
use ui::egui::{self, Align, Label, Layout, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::{chip, controls, face, form, input, menu, theme, words};

use super::usages;
use crate::app::Editor;
use crate::findings;
use crate::forms::{self, LaidFields};
use crate::icons::{self, IconTone};
use crate::project::{ContentEdit, FileBytes};
use crate::shown::{self, ShownBasedOn};
use crate::tabs::{EditorPage, shown_path};
use crate::thing_menu::{self, MenuOn, ThingMenu};
use crate::{lists, naming, schema};

const PICTURE: f32 = 58.0;
const LISTS_WIDTH: f32 = 380.0;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    shown::thing(ui.ctx(), |thing| {
        thing.path = key.to_owned();
        thing.kind = table.to_owned();
    });
    let name = editor.name_of(key);
    let page = EditorPage::for_row(table, key);
    let named = naming::is_on(editor, &page);
    ui.horizontal_top(|ui| {
        picture(editor, ui, table, key);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    menu_of(editor, ui, &page, key);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if named {
                            naming::boxes(editor, ui);
                        } else {
                            titled(editor, ui, &name, table, key);
                        }
                    });
                });
            });
            if named {
                naming::beneath(editor, ui);
            }
            ui.horizontal_wrapped(|ui| {
                based_on(editor, ui, table, key);
                used_by(editor, ui, key);
                based_on_this(editor, ui, table, key);
            });
        });
    });
    if let Some(needs) = findings::needs(editor, key) {
        ui.horizontal_top(|ui| {
            glyph::show(ui, Mark::Warning, 16.0, theme::DANGER);
            ui.add(Label::new(face::small(&needs).color(theme::DANGER)).wrap());
        });
        shown::needs(ui.ctx(), needs);
    }
    let inherits = inherits(editor, key);
    if let Some(inherits) = &inherits {
        ui.label(face::small_faint(inherits));
    }
    shown::thing(ui.ctx(), |thing| {
        thing.name = name;
        thing.inherits = inherits;
    });
    ui.add_space(6.0);
}

fn picture(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Editor { project, form, .. } = editor;
    let Some(project) = project else {
        return;
    };
    let mut budget = u32::MAX;
    let thumbnails = &mut form.thumbnails;
    let picture = icons::picture(ui.ctx(), thumbnails, project, key, &mut budget);
    let side = if picture.is_some() || icons::has_pictures(table) {
        PICTURE
    } else {
        SIGN
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    if side == PICTURE {
        ui.painter().rect(
            rect,
            controls::RADIUS,
            theme::CANVAS,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
    }
    match picture {
        Some(picture) => picture.paint(ui.painter(), rect.shrink(4.0)),
        None => {
            let within = Rect::from_center_size(rect.center(), Vec2::splat(24.0));
            icons::of_table(table).paint(ui.painter(), within, IconTone::Normal);
        }
    }
}

const SIGN: f32 = 28.0;

fn titled(editor: &Editor, ui: &mut Ui, name: &str, table: &str, key: &str) {
    let kind = editor.project.as_ref().map(|project| {
        let index = project.files.index();
        lists::list_of(&index, key).map_or_else(|| schema::title(table), |list| list.one.into())
    });
    let fixed = editor.shapes.is_fixture(table, key);
    let beside = 110.0 + if fixed { 90.0 } else { 0.0 };
    let room = (ui.available_width() - beside).max(80.0);
    let title = egui::WidgetText::from(theme::strong(name).size(24.0)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        room,
        egui::TextStyle::Heading,
    );
    ui.add(Label::new(title)).on_hover_text(shown_path(key));
    if let Some(kind) = kind {
        ui.label(face::TextRole::Band.widget_text(&kind, theme::MUTED));
    }
    if fixed {
        let reason = "Every game has this one: the engine looks for it at this place";
        chip::plain(ui, "always there").on_hover_text(reason);
    }
}

fn menu_of(editor: &mut Editor, ui: &mut Ui, page: &EditorPage, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let menu = ThingMenu::of(&project.files.index(), key);
    let keyed = page.takes_keys();
    let more = controls::tool(ui, Mark::More, "What can be done to it", true);
    let mut picked = None;
    egui::Popup::menu(&more).show(|ui| picked = menu.show(ui, MenuOn::Page { keyed }));
    if let Some(action) = picked {
        thing_menu::act(editor, key, action);
    }
}

fn used_by(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let text = match project.usages.of_content(key).len() {
        0 => "Used by nothing yet".to_owned(),
        uses => format!("Used by {}", words::thousands(uses)),
    };
    let used = chip::picker(ui, text, theme::INPUT, theme::MUTED);
    egui::Popup::from_toggle_button_response(&used)
        .width(LISTS_WIDTH)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                    ui.set_width(LISTS_WIDTH);
                    usages::show_usages_grouped(editor, ui, key);
                });
        });
}

/// The things based on the one at `key`.
fn bases_of(editor: &Editor, table: &str, key: &str) -> Vec<String> {
    let Some(reader) = editor.reader() else {
        return Vec::new();
    };
    let files = reader.scope().files_named(table);
    let mut based: Vec<String> = files
        .into_iter()
        .flat_map(|files| files.based_on(key))
        .map(str::to_owned)
        .collect();
    based.sort();
    based
}

fn based_on_this(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let based = bases_of(editor, table, key);
    shown::thing(ui.ctx(), |thing| thing.bases = based.clone());
    if based.is_empty() {
        return;
    }
    let text = format!("{} based on this", based.len());
    let chip = chip::picker(ui, text, theme::INPUT, theme::MUTED);
    let mut opened = None;
    egui::Popup::menu(&chip).show(|ui| {
        for path in &based {
            let entry = menu::entry(ui, editor.name_of(path)).on_hover_text(shown_path(path));
            if entry.clicked() {
                opened = Some(path.clone());
                ui.close();
            }
        }
    });
    if let Some(path) = opened {
        editor.open_row(table, &path);
    }
}

fn based_on(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if !editor.shapes.table(table).is_some_and(|shape| shape.based) {
        return;
    }
    let Some(reader) = editor.reader() else {
        return;
    };
    let Some(files) = reader.scope().files_named(table) else {
        return;
    };
    // A kind's default file lies under every thing of it, and is none of them.
    if !files.paths().iter().any(|path| path == key) {
        return;
    }
    let base = files.base_of(key).map(str::to_owned);
    let name = base.as_deref().map(|base| editor.name_of(base));
    let count = files.based_on(key).count();
    let text = match &name {
        Some(name) => format!("Based on {name}"),
        None => "Based on —".to_owned(),
    };
    let called = editor.name_of(key);
    let refused = (count > 0).then(|| {
        let are = if count == 1 { "thing is" } else { "things are" };
        format!("{count} {are} based on {called}, so it can't have a base itself")
    });
    let chip = ui
        .add_enabled_ui(refused.is_none(), |ui| {
            chip::picker(ui, text.as_str(), theme::INPUT, theme::MUTED)
        })
        .inner;
    let chip = match (&refused, &base) {
        (Some(refused), _) => chip.on_disabled_hover_text(refused),
        (None, Some(base)) => chip.on_hover_text(shown_path(base)),
        (None, None) => chip.on_hover_text(
            "Every value it doesn't state itself then comes from the thing picked, as that changes",
        ),
    };
    let mut off = None;
    let mut written = None;
    if let (Some(base), Some(name)) = (&base, &name) {
        let open = glyph::button(ui, Mark::Arrow, 18.0, theme::MUTED, &format!("Open {name}"));
        if open.on_hover_text(format!("Open {name}")).clicked() {
            editor.open_row(table, base);
        }
        let said = "Make it stand alone, every value as it is now";
        let cross = controls::remove(ui, said);
        off = Some(cross.rect);
        if cross.clicked() {
            let label = format!("Make {called} stand alone");
            written = Some((label, reader.alone(key)));
        }
    }
    let among = files
        .paths()
        .iter()
        .filter(|path| path.as_str() != key && files.base_of(path).is_none())
        .filter(|path| Some(*path) != base.as_ref())
        .cloned()
        .collect::<Vec<String>>();
    egui::Popup::from_toggle_button_response(&chip)
        .width(300.0)
        .show(|ui| {
            if let Some(picked) = pick_base(editor, ui, &among) {
                let label = format!("Base {called} on {}", editor.name_of(&picked));
                written = Some((label, reader.based_on(key, &picked)));
                ui.close();
            }
        });
    shown::thing(ui.ctx(), |thing| {
        thing.based_on = Some(ShownBasedOn {
            path: base.clone(),
            text: text.clone(),
            rect: chip.rect,
            off,
        });
    });
    match written {
        Some((label, Some(bytes))) => {
            let mut edit = ContentEdit::new(label);
            edit.write(fields_file(key), FileBytes::from(bytes));
            editor.apply(edit);
        }
        Some((_, None)) => editor.warn(format!(
            "{called} lacks a value its base has and nothing may take away"
        )),
        None => {}
    }
}

fn pick_base(editor: &mut Editor, ui: &mut Ui, among: &[String]) -> Option<String> {
    use ui::draft::{draft_of, set_draft};

    let id = ui.id().with("base");
    if menu::opened_afresh(ui, id) {
        set_draft(ui, id, "");
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let search = input::search(ui, &mut typed, "Find what to base it on", None);
    if search.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &search);
    let needle = typed.trim().to_lowercase();
    let mut found: Vec<(String, &String)> = among
        .iter()
        .map(|path| (editor.name_of(path), path))
        .filter(|(name, path)| {
            name.to_lowercase().contains(&needle) || path.to_lowercase().contains(&needle)
        })
        .collect();
    found.sort();
    if found.is_empty() {
        form::hint(ui, "Nothing of that name can be a base");
    }
    let confirmed = ui.input(|i| crate::keymap::EditorKey::Confirm.pressed(i));
    let mut picked = None;
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for (index, (name, path)) in found.iter().enumerate() {
                let lit = index == 0 && !needle.is_empty();
                if forms::add_line(ui, name, shown_path(path), false, lit) {
                    picked = Some((*path).clone());
                }
            }
        });
    if picked.is_none() && confirmed {
        picked = found.first().map(|(_, path)| (*path).clone());
    }
    picked
}

fn inherits(editor: &mut Editor, key: &str) -> Option<String> {
    let laid = laid(editor, key)?;
    let base = laid.base.as_ref()?;
    let (from_base, of) = laid.count_from_base();
    Some(format!(
        "{from_base} of {of} values come from {}",
        base.name
    ))
}

fn laid(editor: &mut Editor, key: &str) -> Option<Arc<LaidFields>> {
    editor.form.laid(editor.project.as_ref()?, key)
}

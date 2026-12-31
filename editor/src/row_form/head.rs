//! The head of a page: the thing's picture and name, what it is based on, what uses it and what
//! is based on it, and in words what it still needs.

use std::sync::Arc;

use engine::core::content::{ContentFile, fields_file, table_of};
use engine::systems::actor::body::BodyDef;
use engine::systems::registry;
use ui::egui::{self, Align, Label, Layout, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::{chip, controls, ends, face, link, menu, space, theme, words};

use super::usages;
use crate::app::Editor;
use crate::findings;
use crate::forms::{FormCx, LaidFields};
use crate::icons::{self, IconTone};
use crate::picker::base::BaseSource;
use crate::picker::{self, Chosen, PickedKey};
use crate::project::{ContentEdit, FileBytes};
use crate::shown::{self, ShownBasedOn};
use crate::tabs::EditorPage;
use crate::thing_menu::{self, MenuOn, ThingMenu};
use crate::views::area::{catalogue, kinds};
use crate::views::body::files;
use crate::views::returned::{self, ThingModel};
use crate::views::world;
use crate::{forms, lists, naming, schema, try_this};

const PICTURE: f32 = 58.0;
const NEEDS: f32 = 18.0;

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    shown::thing(ui.ctx(), |thing| {
        thing.path = key.to_owned();
        thing.kind = table.to_owned();
    });
    if registry().default_of(key).is_some() {
        head_of_default(editor, ui, table, key);
        return;
    }
    let name = editor.name_of(key);
    let page = EditorPage::for_row(table, key);
    let named = naming::is_on(editor, &page);
    ui.horizontal_top(|ui| {
        picture(editor, ui, table, key);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ends::show(
                    ui,
                    editor,
                    |editor, ui| {
                        if named {
                            naming::name_box(editor, ui);
                        } else {
                            titled(editor, ui, &name, table, key);
                        }
                    },
                    |editor, ui| {
                        try_this::button(editor, ui, key);
                        let models = models_of(editor, key);
                        returned::edit_button(editor, ui, &models);
                        menu_of(editor, ui, &page, key, &models);
                    },
                );
            });
            if named {
                naming::beneath(editor, ui);
            }
            let adds_at = forms::beside_adder(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    based_on(editor, ui, table, key);
                    used_by(editor, ui, key);
                    world::areas::make_own_button(editor, ui, table, key);
                    based_on_this(editor, ui, table, key);
                    try_this::why_not(editor, ui, key);
                    put_in_the_world(editor, ui, table, key);
                });
            });
            editor.form.adds_at = Some(adds_at);
        });
    });
    has_problems(editor, ui, key);
    let inherits = inherits(editor, key);
    if let Some(inherits) = &inherits {
        ui.label(face::small_faint(inherits));
    }
    shown::thing(ui.ctx(), |thing| {
        thing.name = name;
        thing.inherits = inherits;
    });
    space::group(ui);
}

/// Says that the thing at `key` has problems, where it has: each stands where it is, and all of them
/// under the pointer.
fn says_problems(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(found) = findings::of_thing(editor, key) else {
        return;
    };
    glyph::show(ui, Mark::Warning, 16.0, theme::DANGER);
    let said = face::small("Has problems.").color(theme::DANGER);
    ui.add(Label::new(said).truncate())
        .on_hover_text(found.under_its_name());
    shown::has_problems(ui.ctx());
}

/// Whether the thing at `key` has problems, in a line whose place is kept while it has none, so the
/// page under it never moves as that comes and goes.
pub(crate) fn has_problems(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let size = egui::vec2(ui.available_width(), NEEDS);
    let (line, _) = ui.allocate_exact_size(size, Sense::hover());
    let within = egui::UiBuilder::new()
        .max_rect(line)
        .layout(Layout::left_to_right(Align::Center));
    // Made with nothing in it too: the rows of the page find the widths they measured last by how
    // many children came before them, and without those the page is drawn once at another length,
    // which moves it where it is scrolled.
    let mut inside = ui.new_child(within);
    says_problems(editor, &mut inside, key);
}

/// The head of the page of what every thing of `table` starts from, the default file at `key`.
fn head_of_default(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let one = lists::list_of_kind(table).map_or(table, |list| list.one);
    let project = editor.project.as_ref();
    let things = project.map_or(0, |project| project.files.index().paths_of(table).count());
    let title = words::capitalised(one);
    ui.horizontal_top(|ui| {
        picture(editor, ui, table, key);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.label(theme::strong(&title).size(24.0));
                ui.label(face::TextRole::Band.widget_text("Default", theme::MUTED));
            });
            let use_it = if things == 1 { "uses it" } else { "use it" };
            let adds_at = forms::beside_adder(ui, |ui| {
                ui.label(face::small_faint(format!(
                    "{} {use_it}",
                    words::thousands(things)
                )));
            });
            editor.form.adds_at = Some(adds_at);
        });
    });
    shown::thing(ui.ctx(), |thing| {
        thing.name = title;
        thing.starts = Some(things);
    });
    space::group(ui);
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
const LEAST_TITLE: f32 = 80.0;

fn titled(editor: &Editor, ui: &mut Ui, name: &str, table: &str, key: &str) {
    let kind = editor.project.as_ref().map(|project| {
        let index = project.files.index();
        lists::list_of(&index, key).map_or_else(|| schema::title(table), |list| list.one.into())
    });
    let kind = kind.map(|kind| {
        face::TextRole::Band
            .widget_text(&kind, theme::MUTED)
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
    });
    let beside = (kind.as_ref()).map_or(0.0, |kind| kind.size().x + ui.spacing().item_spacing.x);
    let room = (ui.available_width() - beside).max(LEAST_TITLE);
    let title = egui::WidgetText::from(theme::strong(name).size(24.0)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        room,
        egui::TextStyle::Heading,
    );
    ui.add(Label::new(title));
    if let Some(kind) = kind {
        ui.add(Label::new(kind));
    }
}

/// The model files of the body at `key`, where it is one.
fn models_of(editor: &Editor, key: &str) -> Vec<ThingModel> {
    let body = table_of(key).filter(|table| *table == BodyDef::TABLE);
    let body = body.and_then(|_| editor.read_so_far::<BodyDef>(key));
    body.map_or_default(|body| files::models_of(&body))
}

fn menu_of(editor: &mut Editor, ui: &mut Ui, page: &EditorPage, key: &str, models: &[ThingModel]) {
    let Some(project) = &editor.project else {
        return;
    };
    let menu = ThingMenu::of(&project.files.index(), key);
    let keyed = page.takes_keys();
    let more = controls::tool(ui, Mark::More, "What can be done to it", true);
    let mut picked = None;
    let mut asked = None;
    egui::Popup::menu(&more).show(|ui| {
        if !models.is_empty() {
            asked = returned::entries(editor, ui, models);
            ui.separator();
        }
        picked = menu.show(ui, MenuOn::Page { keyed });
    });
    if let Some(asked) = asked {
        returned::act(editor, asked);
    }
    if let Some(action) = picked {
        thing_menu::act(editor, key, action);
    }
}

pub(crate) fn used_by(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let text = match usages::count(editor, key) {
        0 => "Used by nothing yet".to_owned(),
        uses => format!("Used by {}", words::thousands(uses)),
    };
    let used = chip::picker(ui, text, theme::INPUT, theme::MUTED);
    usages::used_by(editor, &used, key);
}

/// The button that opens the area worked in last with the thing in hand, for a kind an area is
/// built of.
fn put_in_the_world(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    if !kinds::is_built_of(table) {
        return;
    }
    let button = controls::button(ui, "Put it in the world");
    if let Some(press) = link::pressed(&button) {
        editor.follow(press, |editor| catalogue::put_in_the_world(editor, key));
    }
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
            let entry = menu::entry(ui, editor.name_of(path));
            if let Some(press) = link::pressed(&entry) {
                opened = Some((path.clone(), press));
                ui.close();
            }
        }
    });
    if let Some((path, press)) = opened {
        editor.follow(press, |editor| editor.open_row(table, &path));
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
    let chip = match &refused {
        Some(refused) => chip.on_disabled_hover_text(refused),
        None => chip,
    };
    let mut off = None;
    let mut written = None;
    if let (Some(base), Some(name)) = (&base, &name) {
        let open = format!("Open {name}");
        let arrow = glyph::button(ui, Mark::Arrow, 18.0, theme::MUTED, &open);
        if let Some(press) = link::pressed(&arrow) {
            editor.follow(press, |editor| editor.open_row(table, base));
        }
        let said = "Make it stand alone, every value as it is now";
        let cross = controls::remove(ui, said);
        off = Some(cross.rect);
        if cross.clicked() {
            let label = format!("Make {called} stand alone");
            written = Some((label, reader.alone(key)));
        }
    }
    let held = PickedKey::new(table, base.clone().unwrap_or_default());
    let source = BaseSource { table, key };
    let mut actions = Vec::new();
    let id = ui.id().with("base");
    // The press that asked would close it again as a press outside it.
    if editor.form.base_asked && !ui.input(|input| input.pointer.any_click()) {
        editor.form.base_asked = false;
        match refused {
            Some(refused) => editor.warn(refused),
            None => egui::Popup::open_id(ui.ctx(), id),
        }
    }
    let shown = egui::Popup::from_toggle_button_response(&chip)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(picker::WIDTH)
        .show(|ui| {
            let Editor {
                project,
                form,
                shapes,
                ..
            } = &mut *editor;
            let project = project.as_ref()?;
            let mut cx = FormCx::schemaless(project, shapes, form, &mut actions);
            picker::choose(ui, &mut cx, &source, &held, "", id)
        });
    match shown.and_then(|shown| shown.inner) {
        Some(Chosen::Pick(picked)) if Some(&picked.key) != base.as_ref() => {
            let label = format!("Base {called} on {}", editor.name_of(&picked.key));
            written = Some((label, reader.based_on(key, &picked.key)));
        }
        Some(Chosen::New(action)) => super::act(editor, action, table, key),
        _ => {}
    }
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

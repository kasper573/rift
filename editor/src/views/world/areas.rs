//! The areas a terrain, a liquid or a weather is used by: how many, which, and how one of several
//! areas takes a file of its own in its place.

use engine::core::content::{ContentFile, fields_file, name_of, parent_of, table_of};
use engine::systems::area::AreaDef;
use engine::systems::area::terrain::TerrainDef;
use engine::systems::liquid::LiquidDef;
use ui::egui::{self, Ui};
use ui::{chip, controls, form, menu, theme, words};

use crate::app::Editor;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, FileBytes, Project};
use crate::rows;
use crate::tabs::{EditorPage, shown_path};

/// The areas that use the thing at `key`, in the order of their paths: every area that names it
/// as the game reads the area, whichever file states it for it.
pub(crate) fn using(project: &Project, key: &str) -> Vec<String> {
    let mut areas = project.files.paths_of(AreaDef::TABLE);
    areas.retain(|area| !named_by(project, area, key).is_empty());
    areas.sort();
    areas
}

/// Where the area at `area` names the thing at `key`, as the game reads it: in its own file, or
/// in what its file is laid over, the file it is based on and its kind's defaults.
fn named_by(project: &Project, area: &str, key: &str) -> Vec<String> {
    let Some(laid) = project.laid_json(area) else {
        return Vec::new();
    };
    let of_an_area = |file: &str| {
        let held = content_holding(file).unwrap_or(file);
        table_of(held) == Some(AreaDef::TABLE)
    };
    let known = project.loaded_as(key);
    let mut pointers: Vec<String> = (project.usages.of_content(&known).iter())
        .filter(|usage| of_an_area(&usage.file))
        .filter(|usage| usage.named_in(&laid).as_deref() == Some(key))
        .map(|usage| usage.pointer.clone())
        .collect();
    pointers.sort();
    pointers.dedup();
    pointers
}

/// The area the page in front was opened from, where it was opened from an area's.
pub(crate) fn opened_from(editor: &Editor) -> Option<String> {
    match editor.tabs.came_from()? {
        EditorPage::Area { key } => Some(key.clone()),
        _ => None,
    }
}

/// What the head of the page of the thing at `key`, of `table`, says of the areas that use it:
/// how many paint or lay it, and, opened from one of several, the button that gives that area a
/// file of its own.
pub(crate) fn head(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let areas = using(project, key);
    let does = match table {
        TerrainDef::TABLE => Some("Painted in"),
        LiquidDef::TABLE => Some("Laid in"),
        _ => None,
    };
    let mut opened = None;
    if let Some(does) = does {
        let text = match areas.len() {
            0 => format!("{does} no area yet"),
            count => format!("{does} {}", words::counted(count, "area")),
        };
        let listed = chip::picker(ui, text, theme::INPUT, theme::MUTED);
        egui::Popup::menu(&listed).show(|ui| {
            if areas.is_empty() {
                form::hint(ui, "An area's brush puts it there.");
            }
            for area in &areas {
                let entry = menu::entry(ui, editor.name_of(area)).on_hover_text(shown_path(area));
                if entry.clicked() {
                    opened = Some(area.clone());
                    ui.close();
                }
            }
        });
    }
    if let Some(area) = opened {
        editor.open_row(AreaDef::TABLE, &area);
        return;
    }
    let from = opened_from(editor).filter(|from| areas.len() > 1 && areas.contains(from));
    if let Some(from) = from {
        let said = format!(
            "Gives {} a copy based on this one in its place. Nothing on its ground changes.",
            editor.name_of(&from)
        );
        let own = controls::button(ui, "Make it this area's own").on_hover_text(said);
        if own.clicked()
            && let Err(reason) = make_own(editor, table, key, &from)
        {
            editor.warn(reason);
        }
    }
}

/// Gives the area at `area` a file of its own in the place of the thing at `key`, of `table`,
/// which it names: a new file beside the area, based on the thing, named wherever the area named
/// the thing, as one step. Opens the new file's page, and gives where it landed.
pub(crate) fn make_own(
    editor: &mut Editor,
    table: &str,
    key: &str,
    area: &str,
) -> Result<String, String> {
    let (called, area_called) = (editor.name_of(key), editor.name_of(area));
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let named = named_by(project, area, key);
    if named.is_empty() {
        return Err(format!("{area_called} doesn't use {called}"));
    }
    let name = rows::name_from(&format!("{} {}", name_of(area), name_of(key)));
    let own = rows::new_path(&project.files, parent_of(area), table, &name);
    let mut edit = ContentEdit::new(format!("Make {called} {area_called}'s own"));
    let based = project.reader().new_based_on(table, &own, key);
    let based = based.ok_or_else(|| format!("A copy can't be based on {called}"))?;
    edit.write(fields_file(&own), FileBytes::from(based));
    let laid = project
        .laid_json(area)
        .ok_or_else(|| format!("{area_called} doesn't read"))?;
    let mut fields = (*laid).clone();
    for pointer in &named {
        rows::name_at(&mut fields, pointer, &own);
    }
    edit.write_laid(project, area, &fields);
    editor.try_apply(edit)?;
    editor.form.last_used.used(table, &own);
    editor.open_row(table, &own);
    Ok(own)
}

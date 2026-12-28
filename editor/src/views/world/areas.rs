//! The areas a terrain, a liquid or a weather is used by, and how one of several takes a file of its
//! own in its place.

use std::collections::BTreeSet;

use engine::core::content::{ContentFile, default_file, fields_file, name_of, parent_of, table_of};
use engine::systems::area::AreaDef;
use ui::controls;
use ui::egui::Ui;

use crate::app::Editor;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, FileBytes, Project, scene_kept_in};
use crate::rows;
use crate::tabs::EditorPage;
use crate::usages::{ContentUsage, ContentUsages};

/// The areas that use the thing at `key`, in the order of their paths.
pub(crate) fn using(project: &Project, key: &str) -> Vec<String> {
    let areas = naming(project, &project.usages, key).into_iter();
    areas.map(|(area, _)| area).collect()
}

/// The area the page in front was opened from, where it was opened from an area's.
pub(crate) fn opened_from(editor: &Editor) -> Option<String> {
    match editor.tabs.came_from()? {
        EditorPage::Area { key } => Some(key.clone()),
        _ => None,
    }
}

/// The button at the head of the page of the thing at `key`, of `table`, that gives the area the
/// page was opened from a file of its own, where the thing is that of several areas.
pub(crate) fn make_own_button(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let from = opened_from(editor).filter(|from| {
        let areas = using(project, key);
        areas.len() > 1 && areas.contains(from)
    });
    if let Some(from) = from
        && controls::button(ui, "Make it this area's own").clicked()
        && let Err(reason) = make_own(editor, table, key, &from)
    {
        editor.warn(reason);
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
    let usages = project.usages_now();
    let (_, named) = naming(project, &usages, key)
        .into_iter()
        .find(|(naming, _)| naming == area)
        .ok_or_else(|| format!("{area_called} doesn't use {called}"))?;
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
    for usage in named {
        rows::name_at(&mut fields, &usage.pointer, &own);
    }
    edit.write_laid(project, area, &fields);
    editor.try_apply(edit)?;
    editor.form.last_used.used(table, &own);
    editor.open_row(table, &own);
    Ok(own)
}

/// The areas that name the thing at `path` as the game reads each, in the order of their paths,
/// with where: in its own file, in that of one it is based on, or in what every area starts with.
/// A scene names a ground only as where something lives, which lays none of it.
fn naming<'u>(
    project: &'u Project,
    usages: &'u ContentUsages,
    path: &'u str,
) -> Vec<(String, Vec<ContentUsage>)> {
    let usages = usages.outside_of(path, &project.files).filter(|usage| {
        let thing = content_holding(&usage.file).unwrap_or(&usage.file);
        table_of(thing) == Some(AreaDef::TABLE) && scene_kept_in(&usage.file).is_none()
    });
    let usages: Vec<ContentUsage> = usages.collect();
    reading(project, &usages)
        .into_iter()
        .filter_map(|area| {
            let laid = project.laid_json(&area)?;
            let names = |usage: &&ContentUsage| usage.named_in(&laid).as_deref() == Some(path);
            let named: Vec<_> = usages.iter().filter(names).cloned().collect();
            (!named.is_empty()).then_some((area, named))
        })
        .collect()
}

/// The areas that what stands at `usages` reaches: those whose own files hold it, those based on
/// them, and every area where it is in what each starts with.
fn reading(project: &Project, usages: &[ContentUsage]) -> BTreeSet<String> {
    let holds = |usage: &ContentUsage| {
        let thing = content_holding(&usage.file).unwrap_or(&usage.file);
        thing.to_owned()
    };
    let mut next: Vec<String> = usages.iter().map(holds).collect();
    if next.contains(&default_file(AreaDef::TABLE)) {
        return project.names_of(AreaDef::TABLE).into_iter().collect();
    }
    let reader = project.reader();
    let Some(files) = reader.scope().files_named(AreaDef::TABLE) else {
        return BTreeSet::new();
    };
    let mut areas = BTreeSet::new();
    while let Some(area) = next.pop() {
        if files.id_at(&area).is_some() && !areas.contains(&area) {
            next.extend(files.based_on(&area).map(str::to_owned));
            areas.insert(area);
        }
    }
    areas
}

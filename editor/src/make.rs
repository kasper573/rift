use engine::systems::skill::SKILL_RUNNER;
use std::collections::BTreeMap;

use engine::core::content::files::name_of;
use engine::core::content::{ContentFile, FolderReader, fields_file};
use engine::core::script::Arrow;
use engine::core::script::Node;
use engine::core::script::RunnerKind;
use engine::core::script::ScriptDef;
use engine::core::script::ScriptEvent;
use engine::core::script::ScriptId;
use engine::core::script::ScriptModule;
use engine::core::vfx::shader::SHADER_SOURCE;
use engine::core::vfx::{Stage, VfxShaderDef};
use engine::systems::area::AreaDef;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::item::Used;
use engine::systems::item::{ItemDef, ItemKind, ItemModule};
use engine::systems::skill::{SkillDef, SkillModule};
use serde_json::Value;

use crate::project::{ContentEdit, FileBytes, Project, json_bytes};
use crate::rows;

/// Writes a new content file of `table` at `path` into `edit`, called `name`: its name alone, all
/// else left to what the type's default file states and to its maker. A scene starts empty, and a
/// shader from the source the renderer asks for. Beside a skill stands the script answering used
/// that an active one can't load without.
pub fn content_file(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    path: &str,
    name: &str,
) -> Result<(), String> {
    match table {
        AreaDef::TABLE | BlueprintDef::TABLE => {
            edit.write(
                format!("{path}/{SCENE_FILE}"),
                json_bytes(&Value::Array(Vec::new())),
            );
        }
        VfxShaderDef::TABLE => {
            edit.write(
                format!("{path}/{}", SHADER_SOURCE.named("", "wgsl")),
                FileBytes::from(Stage::EFFECT.spec().blank.as_bytes()),
            );
        }
        _ => {}
    }
    let named = project
        .reader()
        .new_thing(table, path, name)
        .ok_or_else(|| format!("no {table} files in this game's registry"))?;
    if table == SkillDef::TABLE {
        return used_script(edit, project, path, &named);
    }
    edit.write(fields_file(path), FileBytes::from(named));
    Ok(())
}

/// Writes into `edit` the skill at `path`, its fields `named`, run by a new script answering used.
fn used_script(
    edit: &mut ContentEdit,
    project: &Project,
    skill: &str,
    named: &[u8],
) -> Result<(), String> {
    let (reader, script) = answering_used(edit, project, skill, SKILL_RUNNER)?;
    let module = reader.to_json(&SkillModule::Script(ScriptModule {
        script,
        values: BTreeMap::new(),
    }))?;
    let named = serde_json::from_slice(named).map_err(|error| error.to_string())?;
    let fields = reader.with_modules_in(SkillDef::TABLE, &named, &[module])?;
    edit.write_json(fields_file(skill), &fields);
    Ok(())
}

/// Writes into `edit` a script answering used, run by owners of `runs_on`, beside `owner` and named
/// after it. Gives what reads the files with it, and its id there.
pub(crate) fn answering_used(
    edit: &mut ContentEdit,
    project: &Project,
    owner: &str,
    runs_on: RunnerKind,
) -> Result<(FolderReader, ScriptId), String> {
    let used = Node::On {
        event: ScriptEvent::new(Used {}),
        next: Arrow::default(),
    };
    let (_, reader, script) = rows::new_script(
        edit,
        project,
        owner,
        &format!("{}_used", name_of(owner)),
        runs_on,
        BTreeMap::from([("used".to_owned(), used)]),
    )?;
    Ok((reader, script))
}

/// Whether `item` is usable with no script of its own answering used, which the game refuses.
pub(crate) fn usable_without_used(
    project: &Project,
    reader: &FolderReader,
    item: &ItemDef,
) -> bool {
    let answers_used = |module: &ItemModule| {
        let ItemModule::Script(module) = module else {
            return false;
        };
        reader
            .path_of(module.script)
            .and_then(|path| project.read::<ScriptDef>(path).ok())
            .is_some_and(|script| {
                script
                    .nodes
                    .values()
                    .any(|node| matches!(node, Node::On { event, .. } if event.is::<Used>()))
            })
    };
    matches!(item.kind, ItemKind::Usable { casts: None }) && !item.modules.iter().any(answers_used)
}

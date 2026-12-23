use engine::systems::skill::SKILL_RUNNER;
use std::collections::BTreeMap;

use engine::core::content::files::{name_of, with_fields};
use engine::core::content::{ContentFile, FolderReader, InOrder, fields_file};
use engine::core::math::Rgba;
use engine::core::script::Arrow;
use engine::core::script::ListedScriptModule;
use engine::core::script::Node;
use engine::core::script::RunnerKind;
use engine::core::script::ScriptEvent;
use engine::core::script::ScriptId;
use engine::core::script::ScriptModule;
use engine::core::vfx::{ParamValue, ShaderParam, Stage, VfxShaderDef};
use engine::systems::area::AreaDef;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::item::Used;
use engine::systems::skill::SkillDef;
use serde_json::Value;

use crate::project::{ContentEdit, FileBytes, Project, json_bytes};
use crate::row_form::DoingList;
use crate::rows;

/// Writes a new content file of `table` at `path` into `edit`, called `name`: its name alone, all
/// else left to what the type's default file states and to its maker. A scene starts empty, and a
/// shader from the source the renderer asks for. Beside a skill stands the script answering used
/// that an active one runs.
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
        _ => {}
    }
    let named = project
        .reader()
        .new_thing(table, path, name)
        .ok_or_else(|| format!("no {table} files in this game's registry"))?;
    if table == SkillDef::TABLE {
        return used_script(edit, project, path, &named);
    }
    let file = fields_file(path);
    // A sound without a clip is its file of fields alone, whatever little that states.
    let bytes = match table {
        VfxShaderDef::TABLE => {
            let fields = json_bytes(&project.reader().to_json(&soft_disc())?);
            with_fields(&file, SOFT_DISC, &fields)
        }
        _ => with_fields(&file, "", &named),
    };
    let bytes = bytes.unwrap_or(named);
    edit.write(file, FileBytes::from(bytes));
    Ok(())
}

/// What a new shader draws, so that something shows before a line of it is written.
const SOFT_DISC: &str = "\
fn fx(i: FxIn) -> vec4<f32> {
    let from_middle = 2.0 * length(i.uv - vec2<f32>(0.5));
    let seen = params.tint.a * (1.0 - smoothstep(0.3, 1.0, from_middle));
    return vec4<f32>(params.tint.rgb, seen);
}
";

fn soft_disc() -> VfxShaderDef {
    let tint = ShaderParam {
        default: ParamValue::Color(Rgba::WHITE),
        min: None,
        max: None,
    };
    VfxShaderDef {
        stage: Stage::EFFECT,
        reach: None,
        params: InOrder(vec![("tint".to_owned(), tint)]),
        code: SOFT_DISC.to_owned(),
    }
}

/// Writes into `edit` the skill at `path`, its fields `named`, run by a new script answering used.
fn used_script(
    edit: &mut ContentEdit,
    project: &Project,
    skill: &str,
    named: &[u8],
) -> Result<(), String> {
    let (reader, script) = answering_used(edit, project, skill, SKILL_RUNNER)?;
    let module = ListedScriptModule::Script(ScriptModule {
        script,
        values: BTreeMap::new(),
    });
    let fields = serde_json::from_slice(named).map_err(|error| error.to_string())?;
    let module = reader.to_json(&module)?;
    let fields = DoingList::Scripts.with(&reader, SkillDef::TABLE, &fields, &[module])?;
    edit.write_json(fields_file(skill), &fields);
    Ok(())
}

/// Writes into `edit` a script answering used, run by owners of `runs_on`, beside `owner` and named
/// after it. Gives what reads the files with it, and its id there.
fn answering_used(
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

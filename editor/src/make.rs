use engine::systems::skill::SKILL_RUNNER;
use std::cmp::Reverse;
use std::collections::BTreeMap;

use engine::core::content::files::{name_of, with_fields};
use engine::core::content::{ContentFile, FolderReader, InOrder, default_file, fields_file};
use engine::core::math::Rgba;
use engine::core::script::Arrow;
use engine::core::script::ListedScriptModule;
use engine::core::script::Node;
use engine::core::script::RunnerKind;
use engine::core::script::ScriptEvent;
use engine::core::script::ScriptId;
use engine::core::script::ScriptModule;
use engine::core::units::Meters;
use engine::core::vfx::{ParamValue, ShaderParam, Stage, VfxShaderDef};
use engine::systems::area::AreaDef;
use engine::systems::area::prop::{LetsThrough, PropDef};
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::build::{BuildingDef, SpacedWindows, StepsOf};
use engine::systems::item::Used;
use engine::systems::skill::SkillDef;
use engine::{field, field_name};
use serde_json::{Map, Value};

use crate::project::{ContentEdit, FileBytes, Project, json_bytes};
use crate::row_form::DoingList;
use crate::{rows, schema};

/// Writes a new content file of `table` at `path` into `edit`, called `name`: its name alone, all
/// else left to what the type's default file states and to its maker. A scene starts empty, a
/// shader from the source the renderer asks for, and a building with windows and stairs. Beside a
/// skill stands the script answering used that an active one runs.
pub fn content_file(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    path: &str,
    name: &str,
) -> Result<(), String> {
    if table == AreaDef::TABLE {
        edit.write(
            format!("{path}/{SCENE_FILE}"),
            json_bytes(&Value::Array(Vec::new())),
        );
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
        BuildingDef::TABLE => with_fields(&file, "", &whole_house(project, path, &named)?),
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

/// `named`, the fields of the new building at `path`, with the windows and the stairs of the
/// building of the game that most others are based on, or any that has some: no default file names
/// a window or what stairs are of, so a house of its defaults alone would have neither. Where no
/// building has any, they are the nearest window there is and steps of what the roof is of.
fn whole_house(project: &Project, path: &str, named: &[u8]) -> Result<Vec<u8>, String> {
    let reader = project.reader();
    let names = reader.scope().files_named(BuildingDef::TABLE);
    let based_on = |path: &str| names.map_or(0, |names| names.based_on(path).count());
    let mut buildings = project.names_of(BuildingDef::TABLE);
    buildings.sort_by_key(|path| Reverse(based_on(path)));
    let buildings: Vec<_> = buildings
        .iter()
        .filter_map(|path| project.read::<BuildingDef>(path).ok())
        .collect();
    let windows = buildings.iter().find_map(|building| building.windows);
    let stairs = buildings
        .iter()
        .find_map(|building| building.stairs.clone());
    let mut fields: Map<String, Value> =
        serde_json::from_slice(named).map_err(|error| error.to_string())?;
    let windows = match windows {
        Some(windows) => Some(reader.to_json(&windows)?),
        None => nearest_window(project, path).map(|prop| {
            let prop = (field_name!(SpacedWindows, prop).to_owned(), prop.into());
            Value::Object(Map::from_iter([prop]))
        }),
    };
    if let Some(windows) = windows {
        fields.insert(field_name!(BuildingDef, windows).to_owned(), windows);
    }
    let default = default_file(BuildingDef::TABLE);
    let default = project.files.json(&default);
    let roof_of = default
        .as_ref()
        .and_then(|default| default.pointer(field!(BuildingDef, roof.material)));
    let stairs = match (stairs, roof_of) {
        (Some(stairs), _) => Some(reader.to_json(&stairs)?),
        (None, Some(material)) => {
            let made_of = (field_name!(StepsOf, made_of).to_owned(), material.clone());
            let rise = (field_name!(StepsOf, rise).to_owned(), STEP_RISES.0.into());
            let going = (field_name!(StepsOf, going).to_owned(), STEP_GOES.0.into());
            Some(Value::Object(Map::from_iter([made_of, rise, going])))
        }
        (None, None) => None,
    };
    if let Some(stairs) = stairs {
        fields.insert(field_name!(BuildingDef, stairs).to_owned(), stairs);
    }
    Ok(json_bytes(&Value::Object(fields)).to_vec())
}

/// A step a person climbs without a thought.
const STEP_RISES: Meters = Meters(0.2);
const STEP_GOES: Meters = Meters(0.25);

fn nearest_window(project: &Project, path: &str) -> Option<String> {
    let is_window = |prop: &str| is_window(project, prop);
    schema::Nearby::of(project, Some(path)).content_that(PropDef::TABLE, is_window)
}

/// Whether the prop at `path` is set in a wall to be seen through and not walked through.
pub(crate) fn is_window(project: &Project, path: &str) -> bool {
    let prop = project.read::<PropDef>(path);
    let opening = prop.as_ref().ok().and_then(|prop| prop.opening.as_ref());
    opening.is_some_and(|opening| opening.passes == LetsThrough::Sight)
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

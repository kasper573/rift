use std::collections::HashMap;
use std::sync::Arc;

use super::compile::{OwnerRow, Procedure, Scripts, compile_nodes, compile_row};
use super::vocabulary::Vocabulary;
use super::{EventKind, Instances, Owner, RunnerKind, ScriptDef, ScriptError, ScriptModule};
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, ContentRegistry, ContentScope, LoadStep,
    Loading, fields_file,
};
use bevy_ecs::prelude::World;

/// A row whose files name the scripts it runs.
pub trait ScriptedRow: ContentFile {
    const OWNER: RunnerKind;

    /// Every script the row runs, with the place in the row that names it.
    fn scripts(&self) -> Vec<(String, &ScriptModule)>;
}

/// The scripts of `listed`, the list a row's field `scripts` holds.
pub fn listed_scripts(listed: &[ScriptModule]) -> Vec<(String, &ScriptModule)> {
    let placed = |(index, script)| (format!("/scripts/{index}"), script);
    listed.iter().enumerate().map(placed).collect()
}

/// Whether any of `scripts`, a row's own, answers events of `kind`: told from the files alone, so
/// what a row is by what it answers holds while its scripts are still being compiled.
pub fn any_answers(content: &Content, scripts: &[ScriptModule], kind: EventKind) -> bool {
    let read = content.table::<ScriptDef>();
    scripts
        .iter()
        .filter_map(|module| read.get(module.script))
        .any(|script| script.answers(kind))
}

/// Whether every one of `scripts` was read: until then nothing is known of what their row answers.
pub fn all_read(content: &Content, scripts: &[ScriptModule]) -> bool {
    let read = content.table::<ScriptDef>();
    scripts
        .iter()
        .all(|module| read.get(module.script).is_some())
}

/// The scripts among `modules`, a row's own.
pub fn module_scripts<Module>(
    modules: &[Module],
    script: impl Fn(&Module) -> Option<&ScriptModule>,
) -> Vec<(String, &ScriptModule)> {
    modules
        .iter()
        .enumerate()
        .filter_map(|(index, module)| Some((format!("/modules/{index}"), script(module)?)))
        .collect()
}

impl OwnerRow {
    pub fn of_row<Row: ScriptedRow>(id: ContentId<Row>) -> OwnerRow {
        OwnerRow {
            kind: Row::OWNER,
            row: id.raw(),
            object: None,
        }
    }
}

/// Where a script is written: the file and the place in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSite {
    pub file: String,
    pub pointer: String,
}

/// How a feature compiles the scripts of the rows it owns as the game loads.
pub type Binder = fn(&mut Loading, &Content, &mut Bind);

/// The scripts compiled so far as the game loads, and what refused to compile.
#[derive(Default)]
pub struct Bind {
    all: HashMap<OwnerRow, Vec<Arc<Procedure>>>,
    errors: Vec<(ScriptSite, ScriptError)>,
}

impl Bind {
    /// Compiles the modules of `row`. Tells whether they all compiled: a row whose scripts
    /// don't has failed, so the rules about what its scripts do leave it to its own errors.
    pub fn bind(
        &mut self,
        content: &Content,
        row: OwnerRow,
        label: String,
        modules: Vec<(ScriptSite, &ScriptModule)>,
    ) -> bool {
        if modules.is_empty() {
            return true;
        }
        let scripts: Vec<&ScriptModule> = modules.iter().map(|(_, module)| *module).collect();
        match compile_row(content, row, &label, &scripts) {
            Ok(procedures) => {
                self.all.insert(row, procedures);
                true
            }
            Err(failed) => {
                self.errors.extend(
                    failed
                        .into_iter()
                        .map(|failed| (modules[failed.module].0.clone(), failed.error)),
                );
                false
            }
        }
    }

    /// Compiles `nodes` the engine wrote for `row` itself, which a file at `site` stands for in
    /// errors.
    pub fn bind_nodes(
        &mut self,
        content: &Content,
        row: OwnerRow,
        label: &str,
        nodes: &std::collections::BTreeMap<String, super::Node>,
        site: ScriptSite,
    ) {
        match compile_nodes(content, row, label, nodes) {
            Ok(procedure) => {
                self.all.insert(row, vec![procedure]);
            }
            Err(error) => self.errors.push((site, error)),
        }
    }

    /// The scripts compiled for `row` so far.
    pub fn of(&self, row: OwnerRow) -> &[Arc<Procedure>] {
        self.all.get(&row).map_or(&[][..], Vec::as_slice)
    }

    /// Binds the scripts of every row of `Row`.
    pub fn bind_table<Row: ScriptedRow>(&mut self, loading: &mut Loading, content: &Content) {
        for (id, def) in loading.rows::<Row>(content) {
            let key = id.path(content);
            let scripts = def.scripts().into_iter().map(|(pointer, script)| {
                let file = fields_file(key);
                (ScriptSite { file, pointer }, script)
            });
            let modules = scripts.collect();
            if !self.bind(
                content,
                OwnerRow::of_row(id),
                owner_label(key, None),
                modules,
            ) {
                loading.fail(id);
            }
        }
    }
}

/// What a script's owner is called in errors: the file, and the object within it when there is one.
pub fn owner_label(path: &str, object: Option<&str>) -> String {
    match object {
        Some(object) => format!("{path}{OF_ROW}{object}"),
        None => path.to_owned(),
    }
}

/// What saves call the scripts content calls `label`, a script file or an object of a row: the
/// file by its identity.
pub fn saved_label(content: &Content, label: &str) -> String {
    let (path, object) = match label.split_once(OF_ROW) {
        Some((path, object)) => (path, Some(object)),
        None => (label, None),
    };
    let scope = ContentScope::of(content);
    owner_label(scope.identity_at(path).unwrap_or(path), object)
}

/// Parts a row's path from the object of it a label names.
const OF_ROW: &str = " › ";

/// Where the scripts of `row` are written.
pub fn owner_site(content: &Content, row: OwnerRow) -> ScriptSite {
    (Vocabulary::get().spec(row.kind).site)(content, row)
}

/// What the file the scripts of `row` run in is called, where it has a name of its own.
pub fn owner_name(content: &Content, row: OwnerRow) -> Option<String> {
    (Vocabulary::get().spec(row.kind).name)(content, row)
}

pub(super) fn any_site(_: &Content, _: OwnerRow) -> ScriptSite {
    ScriptSite {
        file: fields_file(""),
        pointer: "/modules".to_owned(),
    }
}

/// Registers the compiling of every script as the game loads.
pub fn content(registry: &mut ContentRegistry) {
    registry.hook(LoadStep::Expand, build_all);
}

fn build_all(loading: &mut Loading) {
    let content = loading.content();
    let mut bind = Bind::default();
    for binder in Vocabulary::get().binders() {
        binder(loading, &content, &mut bind);
    }
    for (site, error) in bind.errors {
        let (file, pointer) = match (&error.script, &error.node) {
            (Some(script), Some(node)) => (fields_file(script), format!("/nodes/{node}")),
            (Some(script), None) => (fields_file(script), String::new()),
            (None, Some(node)) => (site.file.clone(), format!("{}/nodes/{node}", site.pointer)),
            (None, None) => (site.file.clone(), site.pointer.clone()),
        };
        let found = match &error.node {
            Some(node) => format!("{node} in {}", error.owner),
            None => error.owner.clone(),
        };
        loading.json_error(
            file,
            &pointer,
            ContentProblem::new(error.rule, found, error.expected),
        );
    }
    loading.built(Scripts(Arc::new(bind.all)));
}

/// Starts the scripts of every owner that lives as long as a world of the game does.
pub fn spawn_world_owners(world: &mut World) {
    let scripts = world.resource::<Scripts>().clone();
    let vocabulary = Vocabulary::get();
    let mut instances = world.resource_mut::<Instances>();
    for (row, procedures) in scripts.owners() {
        if vocabulary.spec(row.kind).starts_with_world {
            instances.spawn_owner(Owner::Row(row.kind, row.row), procedures.clone());
        }
    }
}

//! The modules of a thing on its page: what it does, each on a card that folds to a sentence.

use std::collections::BTreeSet;

use engine::core::content::serial::TypeTag;
use engine::core::content::{ContentFile, FolderReader, MODULES, ModuleRule};
use engine::core::script::{ListedScriptModule, RunnerKind, ScriptModule};
use engine::systems::quest::{ObjectiveKind, QuestDef};
use engine::systems::registry;
use serde_json::Value;
use ui::egui::{self, Rect, Ui};
use ui::field::{self, FieldAct, FieldState, beside_of};
use ui::fold::FoldCard;
use ui::glyph::Mark;
use ui::list_row::RowMarks;
use ui::{controls, face, form, menu, panel, sheet};

use super::runnable_script;
use super::scripts::{self, script_module_body, script_summary, summary_of};
use crate::forms::{self, AddedKind, FormAction, FormChange, FormCx, PageHeading, Standing};
use crate::schema::{self, SchemaKind, SchemaShapes, SchemaVariant};
use crate::shown::{self, ShownList, ShownListRow};

/// The key a kind that takes nothing but scripts lists them under.
const SCRIPTS: &str = "scripts";

/// Where a thing lists what it does: among its modules, or for a kind that takes nothing but
/// scripts, in a list of those.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DoingList {
    Modules,
    Scripts,
}

impl DoingList {
    pub fn of(shapes: &SchemaShapes, table: &str) -> Option<DoingList> {
        if registry().holds_modules(table) {
            return Some(DoingList::Modules);
        }
        let lists = RunnerKind::named(table).is_some()
            && !schema::property(shapes.shape_of(table), SCRIPTS).is_null();
        lists.then_some(DoingList::Scripts)
    }

    /// The list at `pointer` of the file of a thing, where it is one of these.
    pub fn at(pointer: &str) -> Option<DoingList> {
        [DoingList::Modules, DoingList::Scripts]
            .into_iter()
            .find(|list| list.pointer() == pointer)
    }

    /// `module` as the list keeps it in the thing's file.
    pub fn kept(self, reader: &FolderReader, module: Value) -> Result<Value, String> {
        match self {
            DoingList::Modules => Ok(module),
            DoingList::Scripts => {
                let ListedScriptModule::Script(script) = reader.from_json(&module)?;
                reader.to_json(&script)
            }
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DoingList::Modules => MODULES,
            DoingList::Scripts => SCRIPTS,
        }
    }

    /// Where the list is, as a pointer into its file.
    pub fn pointer(self) -> String {
        format!("/{}", self.key())
    }

    /// What `row`, the fields of a thing of `table`, lists, each as a module.
    pub fn held(
        self,
        reader: &FolderReader,
        table: &str,
        row: &Value,
    ) -> Result<Vec<Value>, String> {
        match self {
            DoingList::Modules => Ok(reader.modules_in(table, row)),
            DoingList::Scripts => {
                let scripts: Vec<ScriptModule> = match row.get(SCRIPTS) {
                    Some(held) => reader.from_json(held)?,
                    None => Vec::new(),
                };
                let listed = scripts.into_iter().map(ListedScriptModule::Script);
                listed.map(|module| reader.to_json(&module)).collect()
            }
        }
    }

    /// `row` listing `held` in place of its own.
    pub fn with(
        self,
        reader: &FolderReader,
        table: &str,
        row: &Value,
        held: &[Value],
    ) -> Result<Value, String> {
        if self == DoingList::Modules {
            return reader.with_modules_in(table, row, held);
        }
        let scripts = held.iter().map(|module| {
            let ListedScriptModule::Script(script) = reader.from_json(module)?;
            Ok(script)
        });
        let scripts: Vec<ScriptModule> = scripts.collect::<Result<_, String>>()?;
        let mut row = row.clone();
        let fields = row.as_object_mut().ok_or("its file holds no object")?;
        if scripts.is_empty() {
            fields.shift_remove(SCRIPTS);
        } else {
            fields.insert(SCRIPTS.to_owned(), reader.to_json(&scripts)?);
        }
        Ok(row)
    }

    /// Whether the list of a thing of `table` holding `held` may take `module` as well.
    pub fn takes(self, table: &str, held: &[Value], module: &Value) -> bool {
        self == DoingList::Scripts || registry().takes_module(table, held, module)
    }

    /// The kinds of module the list of a thing of `table` holds.
    pub fn variants<'s>(self, shapes: &'s SchemaShapes, table: &str) -> Vec<SchemaVariant<'s>> {
        if self == DoingList::Modules {
            return shapes.module_variants(table);
        }
        match schema::kind(&shapes.script_module, &shapes.script_module) {
            SchemaKind::Union(variants) => variants,
            _ => Vec::new(),
        }
    }

    /// How many of `module` the list of a thing of `table` may hold: none it knows no rule for.
    pub fn rule(self, table: &str, module: &Value) -> Option<ModuleRule> {
        match self {
            DoingList::Modules => registry().module_rule(table, module),
            DoingList::Scripts => {
                let tag = TypeTag::of_json(module)?;
                (tag == ScriptModule::TAG).then_some(ModuleRule::AnyNumber)
            }
        }
    }
}

pub(super) enum ModuleOp {
    Copy(usize),
    Paste,
}

pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    (does, table, key): (DoingList, &str, &str),
    (raw, modules): (&Value, &mut Result<Vec<Value>, String>),
    ops: &mut Vec<ModuleOp>,
    selected: Option<usize>,
) -> FormChange {
    let modules = match modules {
        Ok(modules) => modules,
        Err(error) => {
            sheet::section(ui, HEADING);
            form::hint(ui, &format!("Shows once the rest reads: {error}"));
            return FormChange::default();
        }
    };
    let variants = does.variants(cx.shapes, table);
    let mut changed = FormChange::default();
    let pointer = does.pointer();
    let stands = forms::standing_of(cx, does.key(), raw, &pointer);
    let top = ui.cursor().min;
    let head = sheet::section_with(ui, HEADING, |ui| {
        if controls::button(ui, "Paste")
            .on_hover_text("Paste copied modules")
            .clicked()
        {
            ops.push(ModuleOp::Paste);
        }
        let stands = stands.as_ref()?;
        let width = ui.available_width().min(STANDS);
        // The arrow says what it does and not the value that returns, a whole list.
        let (state, own) = match stands.state() {
            FieldState::Changed { back } => (FieldState::TakenOff { gone: back }, true),
            state => (state, false),
        };
        let beside = beside_of(ui, HEADING, state, cx.room, width);
        if own {
            ui.label(face::small_faint("Its own list"));
        }
        Some(beside)
    });
    if let (Some(stands), Some(beside)) = (&stands, head) {
        forms::tell_field(ui, cx, (HEADING, stands, &pointer), None, top, beside);
    }
    if head.and_then(|beside| beside.act) == Some(FieldAct::BackToInherited) {
        cx.actions.push(FormAction::BackToInherited {
            pointer: pointer.clone(),
        });
    }
    let size = egui::vec2(200.0, controls::CONTROL_HEIGHT);
    cx.state.headings.push(PageHeading {
        title: HEADING.to_owned(),
        rect: Rect::from_min_size(top, size),
    });
    let mut edit = None;
    let mut objectives = 0;
    let count = modules.len();
    let list = ui.id().with("modules");
    let mut drawn = Vec::new();
    let probed = shown::probed(ui.ctx());
    let mut told = Vec::new();
    let mut headed = BTreeSet::new();
    let follows = match &stands {
        Some(Standing::Inherited { from, .. }) => Some(from.clone()),
        _ => None,
    };
    for (index, module) in modules.iter_mut().enumerate() {
        let path = format!("{pointer}/{index}");
        let single = does.rule(table, module) == Some(ModuleRule::AtMostOne);
        let tag = TypeTag::of_json(module).unwrap_or_default();
        let is_script = tag == ScriptModule::TAG;
        let is_objective = table == QuestDef::TABLE && ObjectiveKind::of(&tag).is_some();
        objectives += usize::from(is_objective);
        let folds = format!("{key}{path}");
        let open = match (
            cx.state.folded.contains(&folds),
            cx.state.unfolded.contains(&folds),
        ) {
            (true, _) => false,
            (false, true) => true,
            (false, false) => !is_script || selected == Some(index),
        };
        let title = schema::title(&tag);
        if headed.insert(title.clone()) {
            cx.heading(&title, ui.cursor().min);
        }
        let mut marks = RowMarks::default();
        let mut said = String::new();
        let shown = panel::in_view(ui, ui.id().with(&folds), |ui| {
            let sentence = match () {
                () if is_script => cx
                    .project
                    .reader()
                    .from_json::<ListedScriptModule>(module)
                    .map_or_else(
                        |error| error,
                        |ListedScriptModule::Script(typed)| script_summary(cx.project, &typed),
                    ),
                () if is_objective => format!("objective {objectives}"),
                () => summary_of(cx, module),
            };
            if probed {
                said = format!("{} · {sentence}", schema::title(&tag));
            }
            let variant = schema::variant_of(&variants, module);
            let about = variant.and_then(|variant| schema::description(variant.schema));
            FoldCard {
                id: list.with(index),
                title: &schema::title(&tag),
                about,
                sentence: &sentence,
                state: FieldState::Set { off: false },
                said: is_objective
                    .then_some(sentence.as_str())
                    .filter(|_| open)
                    .or(follows.as_deref()),
                open,
                marked: selected == Some(index),
                room: cx.room,
            }
            .show(
                ui,
                |ui| {
                    if count > 1 {
                        marks.grip = Some(controls::drag_handle(ui, list, index).rect);
                    }
                    let more = controls::tool(ui, Mark::More, "What can be done to it", true);
                    egui::Popup::menu(&more).show(|ui| {
                        if menu::entry(ui, "Copy").clicked() {
                            ops.push(ModuleOp::Copy(index));
                            ui.close();
                        }
                        let twice = menu::entry_if(ui, !single, "Duplicate");
                        if twice
                            .on_disabled_hover_text("A thing has at most one of these")
                            .clicked()
                        {
                            edit = Some(ModuleEdit::Duplicate(index));
                            ui.close();
                        }
                        ui.separator();
                        if let Some((from, to)) = menu::move_entries(ui, index, count) {
                            edit = Some(ModuleEdit::Swap(from, to));
                        }
                    });
                    let remove = controls::remove(ui, &format!("Remove {}", schema::title(&tag)));
                    marks.remove = Some(remove.rect);
                    if remove.clicked() {
                        edit = Some(ModuleEdit::Remove(index));
                    }
                },
                |ui| {
                    if follows.is_some() {
                        ui.multiply_opacity(field::INHERITED);
                    }
                    changed |= cx.within_part(|cx| {
                        cx.following(follows.clone(), |cx| {
                            card_body(ui, cx, table, &variants, module, &path)
                        })
                    });
                },
            )
        });
        ui.add_space(2.0);
        let Some(shown) = shown else {
            continue;
        };
        if probed {
            told.push(ShownListRow {
                pointer: path.clone(),
                said,
                rect: shown.rect.intersect(ui.clip_rect()),
                open: Some(open),
                marked: selected == Some(index),
                marks,
            });
        }
        cx.drawn(ui, &path, shown.rect);
        cx.say_takers(ui, &path);
        drawn.push((index, shown.rect));
        if shown.turned {
            if open {
                cx.state.unfolded.remove(&folds);
                cx.state.folded.insert(folds);
            } else {
                cx.state.folded.remove(&folds);
                cx.state.unfolded.insert(folds);
            }
        }
    }
    cx.drawn(ui, &pointer, Rect::from_min_max(top, ui.min_rect().max));
    shown::list(
        ui.ctx(),
        ShownList {
            pointer: pointer.clone(),
            heading: HEADING.to_owned(),
            rows: told,
            add: None,
        },
    );
    if let Some((from, to)) = controls::dropped_row(ui, list, &drawn) {
        edit = Some(ModuleEdit::Move(from, to));
    }
    if let Some(edit) = edit {
        cx.rows_changed();
        match edit {
            ModuleEdit::Remove(index) => {
                modules.remove(index);
            }
            ModuleEdit::Duplicate(index) => modules.insert(index + 1, modules[index].clone()),
            ModuleEdit::Swap(a, b) => modules.swap(a, b),
            ModuleEdit::Move(from, to) => {
                let moved = modules.remove(from);
                modules.insert(to, moved);
            }
        }
        changed = FormChange::at(&pointer);
    }
    changed
}

pub(super) const HEADING: &str = "What it does";
const STANDS: f32 = 170.0;

enum ModuleEdit {
    Remove(usize),
    Duplicate(usize),
    Swap(usize, usize),
    Move(usize, usize),
}

/// The kinds of module a thing of `table` that has `held` can take.
pub(super) fn kinds(cx: &FormCx, does: DoingList, table: &str, held: &[Value]) -> Vec<AddedKind> {
    let variants = does.variants(cx.shapes, table);
    let kinds = variants.iter().map(|variant| {
        let template = schema::variant_template(cx.root, variant, cx.nearby());
        let there = !does.takes(table, held, &template);
        AddedKind {
            title: schema::title(&variant.tag),
            about: schema::description(variant.schema)
                .unwrap_or_default()
                .to_owned(),
            blocked: there.then_some("It has one already, and can have only one"),
        }
    });
    kinds.collect()
}

/// Adds to `held` the kind of module at `index` among [`kinds`]. A script module names the nearest
/// script run by things of `table`, and where there is none, one is made for it.
pub(super) fn add(
    cx: &mut FormCx,
    does: DoingList,
    table: &str,
    held: &mut Vec<Value>,
    index: usize,
) -> FormChange {
    let Some(module) = fresh(cx, does, table, index) else {
        cx.actions.push(FormAction::NewScriptModule);
        return FormChange::default();
    };
    let at = format!("{}/{}", does.pointer(), held.len());
    held.push(module);
    cx.come_to(&at);
    cx.row_added(at);
    FormChange::at(&does.pointer())
}

/// The kind of module at `index` among [`kinds`] as it is added: none for a script no thing of
/// `table` could run yet.
pub(super) fn fresh(cx: &FormCx, does: DoingList, table: &str, index: usize) -> Option<Value> {
    let variants = does.variants(cx.shapes, table);
    let variant = variants.get(index)?;
    let (true, Some(kind)) = (variant.tag == ScriptModule::TAG, RunnerKind::named(table)) else {
        return Some(schema::variant_template(cx.root, variant, cx.nearby()));
    };
    let script = runnable_script(cx, kind)?;
    let module = ScriptModule {
        script,
        values: scripts::required_values(cx, script),
    };
    cx.project
        .reader()
        .to_json(&ListedScriptModule::Script(module))
        .ok()
}

/// The fields of a script the list `path` is in keeps, as the thing's file holds it.
pub(super) fn script_body(
    ui: &mut Ui,
    cx: &mut FormCx,
    table: &str,
    script: &mut Value,
    path: &str,
) -> FormChange {
    forms::as_type(ui, cx, script, path, |ui, cx, script: &mut ScriptModule| {
        script_module_body(ui, cx, table, script, path)
    })
}

pub(super) fn card_body(
    ui: &mut Ui,
    cx: &mut FormCx,
    table: &str,
    variants: &[SchemaVariant],
    module: &mut Value,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    match schema::variant_of(variants, module) {
        Some(variant) if variant.tag == ScriptModule::TAG => {
            changed |= forms::as_type(
                ui,
                cx,
                module,
                path,
                |ui, cx, ListedScriptModule::Script(typed)| {
                    script_module_body(ui, cx, table, typed, path)
                },
            );
        }
        Some(variant) if schema::is_fieldless(variant.schema) => {
            form::hint(ui, &fieldless_note(variant.schema));
        }
        Some(variant) => {
            changed |= forms::object_without(ui, cx, variant.schema, module, path, &[]);
        }
        None => field::refusal(ui, "No thing of this kind has a module of this name"),
    }
    changed
}

fn fieldless_note(variant: &Value) -> String {
    match schema::description(variant) {
        Some(description) => format!("No fields. {description}"),
        None => "No fields: having it is the setting.".to_owned(),
    }
}

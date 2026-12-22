//! What the scripts of everything that owns any do: one tree a trigger, as typed nodes numbered in
//! the order a flow comes to them, and what the owner's card says it does.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;

use engine::core::content::serial::json_of;
use engine::core::content::{Content, ContentId};
use engine::core::script::{
    Arrow, Choice, DialogueCamera, DialogueLine, DialogueNode, Exit, Node, OwnerRow, ScriptDef,
    ScriptEffect, ScriptEvent, ScriptId, ScriptModule, ScriptedRow, Scripts, Target, ValueType,
    VarValue, Variable, VariableType,
};
use engine::core::text::TextFx;
use engine::core::units::Seconds;
use engine::systems::GameSettings;
use engine::systems::area::spawnable::SpawnableDef;
use engine::systems::area::{self, AreaDef, AreaId, AreaModule, ObjectShape};
use engine::systems::combat;
use engine::systems::command::TerminalCommandDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::dialogue::span::ScriptSpan;
use engine::systems::dialogue::{ScriptLine, Speaker};
use engine::systems::item::ItemDef;
use engine::systems::mount::MountDef;
use engine::systems::npc::{NpcDef, absence};
use engine::systems::quest::QuestDef;
use engine::systems::resource::ResourceDef;
use engine::systems::shield::effects::{HoldShield, ShieldGain};
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::status::aspect::Activated;
use engine::systems::status::effects::{
    BanActs, Boost, Conceal, Empower, Exempt, Perceive, Resist, Ward,
};
use engine::systems::status::traits::BlowCondition;
use engine::systems::status::{self, StatusEffectDef};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::exact::{Corners, Exact, Point};
use super::{Kinded, file_in, hash, sort_written};
use crate::dump::canonical;

/// Writes every owner of scripts of `content` into `folder`, each under its own name, and every
/// script no owner names under the script's. Hands back how many it wrote.
pub fn write(content: &Content, folder: &Path) -> io::Result<usize> {
    let mut book = Book {
        content,
        folder,
        told: HashSet::new(),
        named: RefCell::default(),
        files: 0,
    };
    book.rows::<ItemDef>()?;
    book.rows::<SkillDef>()?;
    book.rows::<StatusEffectDef>()?;
    book.rows::<MountDef>()?;
    book.rows::<QuestDef>()?;
    book.rows::<ShopDef>()?;
    book.rows::<RecipeBookDef>()?;
    book.rows::<SpawnableDef>()?;
    book.rows::<ResourceDef>()?;
    book.npcs()?;
    book.areas()?;
    book.commands()?;
    book.unowned()?;
    for (row, procedures) in content.built::<Scripts>().owners() {
        if !book.told.contains(row) {
            let label = procedures.first().map_or("", |procedure| &procedure.label);
            return Err(io::Error::other(format!(
                "a {} runs {label}, and no owner of its kind was written",
                row.kind.name()
            )));
        }
    }
    Ok(book.files)
}

#[derive(Serialize)]
struct Owner {
    /// What a command line fills, in the order it is typed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<Input>,
    scripts: Owned,
    #[serde(skip_serializing_if = "Card::is_blank")]
    card: Card,
    /// What the signs it leaves while away do.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notices: Vec<Notice>,
}

#[derive(Serialize)]
struct Input {
    name: String,
    #[serde(flatten)]
    takes: InputKind,
    optional: bool,
}

impl Input {
    fn of(name: &str, variable: &Variable, optional: bool) -> Input {
        Input {
            name: name.to_owned(),
            takes: InputKind {
                r#type: variable.ty,
                table: variable.table.clone(),
                default: variable.default.clone(),
            },
            optional,
        }
    }
}

#[derive(Serialize)]
struct InputKind {
    r#type: VariableType,
    table: Option<String>,
    default: Option<VarValue>,
}

#[derive(Serialize)]
struct Notice {
    during: String,
    scripts: Owned,
}

#[derive(Serialize)]
struct AreaOwners {
    area: Owned,
    objects: Vec<ObjectOwner>,
    groups: Vec<GroupOwner>,
}

#[derive(Serialize)]
struct ObjectOwner {
    name: Option<String>,
    title: Option<String>,
    at: ObjectPlace,
    scripts: Owned,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ObjectPlace {
    Point(Point),
    Over(Corners),
}

#[derive(Serialize)]
struct GroupOwner {
    group: String,
    at: Point,
    yaw: Exact,
    scripts: Owned,
}

/// What everything one owner runs does.
#[derive(Default, Serialize)]
struct Owned {
    state: Vec<Slot>,
    /// What the owner holds on whoever it is active on, from the moment it is.
    traits: Vec<Kinded>,
    triggers: Vec<Trigger>,
    /// What tells apart the blows its traits are held under, as saved characters hold it.
    saved_conditions: Vec<String>,
}

impl Owned {
    fn is_blank(&self) -> bool {
        self.state.is_empty() && self.traits.is_empty() && self.triggers.is_empty()
    }
}

#[derive(Serialize)]
struct Slot {
    name: String,
    r#type: ValueType,
}

/// What one event sets off: the nodes a flow comes to, the first being where it starts.
#[derive(Serialize)]
struct Trigger {
    on: Kinded,
    nodes: Vec<Step>,
}

#[derive(Serialize)]
struct Step {
    number: usize,
    does: Doing,
    leads: Vec<Lead>,
}

/// Where a node goes on to by one of its ways out.
#[derive(Serialize)]
struct Lead {
    by: Way,
    to: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Way {
    Named(&'static str),
    Output(usize),
    Choice(usize),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Doing {
    If {
        test: Value,
    },
    Random {
        weights: Vec<u32>,
    },
    Repeat {
        times: Value,
        at_most: u32,
    },
    Wait {
        seconds: Value,
        at_most: Seconds,
    },
    Set {
        values: Vec<Assigned>,
    },
    Run {
        into: Option<String>,
        does: Called,
    },
    Return {
        value: Option<Value>,
    },
    Dialogue(Talk),
    Effect {
        #[serde(flatten)]
        effect: Kinded,
        /// How what the effect opens is seen, for one that goes on with the conversation.
        #[serde(skip_serializing_if = "Option::is_none")]
        camera: Option<DialogueCamera>,
    },
}

/// What a call runs, told without a word of which file holds it.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Called {
    Runs(Vec<Trigger>),
    /// One already running where it is called, so many calls up.
    Again(usize),
}

#[derive(Serialize)]
struct Assigned {
    slot: AssignedSlot,
    name: String,
    r#type: Option<ValueType>,
    to: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum AssignedSlot {
    Local,
    State,
}

#[derive(Serialize)]
struct Talk {
    /// What a character who heard it is saved as having heard.
    heard_as: String,
    lines: Vec<Line>,
    choices: Vec<Offer>,
}

#[derive(Serialize)]
struct Line {
    by: LineSpeaker,
    gesture: Option<String>,
    camera: DialogueCamera,
    text: Vec<Span>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum LineSpeaker {
    Npc(String),
    Object,
    Narrator,
    Character,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Span {
    Text { text: String, fx: Vec<Value> },
    Input(Value),
    Value { value: Value, fx: Vec<Value> },
}

#[derive(Serialize)]
struct Offer {
    label: Vec<Span>,
    requires: Option<Value>,
    reveal: Vec<&'static str>,
    warn: Option<String>,
}

/// What a card says an owner's scripts do, in the order it says it.
#[derive(Default, Serialize)]
struct Card {
    holds: Vec<String>,
    deals: Vec<String>,
    applies: Vec<String>,
    cures: Vec<String>,
}

impl Card {
    fn of(content: &Content, row: OwnerRow) -> Card {
        Card {
            holds: status::traits::lines(content, row)
                .iter()
                .map(|line| line.plain_words(content))
                .collect(),
            deals: combat::effects::dealt_lines(content, row, None),
            applies: status::effects::applied_by(content, row)
                .into_iter()
                .map(|status| status.path(content).to_owned())
                .collect(),
            cures: status::effects::cure_lines(content, row),
        }
    }

    fn is_blank(&self) -> bool {
        self.holds.is_empty()
            && self.deals.is_empty()
            && self.applies.is_empty()
            && self.cures.is_empty()
    }
}

struct Book<'c> {
    content: &'c Content,
    folder: &'c Path,
    /// The owners written so far, to hold them to those the engine runs scripts for.
    told: HashSet<OwnerRow>,
    /// The scripts some owner names, or a script an owner names calls.
    named: RefCell<HashSet<ScriptId>>,
    files: usize,
}

impl<'c> Book<'c> {
    fn rows<Row: ScriptedRow>(&mut self) -> io::Result<()> {
        for (id, _) in self.content.table::<Row>().iter() {
            let owner = self.row(id)?;
            self.owner(id.path(self.content), owner)?;
        }
        Ok(())
    }

    fn npcs(&mut self) -> io::Result<()> {
        let content = self.content;
        let settings = content.try_built::<GameSettings>();
        for (id, def) in content.table::<NpcDef>().iter() {
            let path = id.path(content);
            let mut owner = self.row(id)?;
            let own = content.built::<Scripts>().of(OwnerRow::of_row(id));
            for (span, nodes) in absence::notice_scripts(id, def, own, settings) {
                let row = OwnerRow::of_notice(id, span);
                let label = content
                    .built::<Scripts>()
                    .of(row)
                    .first()
                    .map_or("", |procedure| procedure.label.as_str());
                let during = def
                    .absence()
                    .and_then(|absence| absence.spans.get(span.0 as usize))
                    .map(|span| span.time.0.clone())
                    .unwrap_or_default();
                let mut scripts = Owned::default();
                Reading {
                    book: self,
                    path: label,
                    nodes: &nodes,
                    locals: &BTreeMap::new(),
                    state: &BTreeMap::new(),
                    camera: DialogueCamera::default(),
                    values: HashMap::new(),
                    open: BTreeSet::new(),
                    calls: Vec::new(),
                }
                .into_owned(&mut scripts)?;
                owner.notices.push(Notice { during, scripts });
                self.told.insert(row);
            }
            self.owner(path, owner)?;
        }
        Ok(())
    }

    fn areas(&mut self) -> io::Result<()> {
        let content = self.content;
        for id in content.ids::<AreaDef>() {
            let owners = self.area(id)?;
            if !owners.area.is_blank() || !owners.objects.is_empty() || !owners.groups.is_empty() {
                self.file(id.path(content), &owners)?;
            }
        }
        Ok(())
    }

    fn area(&mut self, id: AreaId) -> io::Result<AreaOwners> {
        let content = self.content;
        let placed = area::placed(content, id);
        let own: Vec<&ScriptModule> = placed
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Script(script) => Some(script),
                _ => None,
            })
            .collect();
        let mut owners = AreaOwners {
            area: self.owned(OwnerRow::of_area(id), &own)?,
            objects: Vec::new(),
            groups: Vec::new(),
        };
        for (index, object) in area::objects(placed) {
            let modules: Vec<&ScriptModule> = object.scripts.iter().collect();
            let scripts = self.owned(OwnerRow::of_object(id, index), &modules)?;
            if !scripts.is_blank() {
                owners.objects.push(ObjectOwner {
                    name: object.name.clone(),
                    title: object.title.clone(),
                    at: match object.shape {
                        ObjectShape::Point(at) => ObjectPlace::Point(at.into()),
                        ObjectShape::Rect(rect) => ObjectPlace::Over(rect.into()),
                    },
                    scripts,
                });
            }
        }
        for (ordinal, group) in area::placements(content, id).iter().enumerate() {
            let modules: Vec<&ScriptModule> =
                group.scripts.iter().map(|(_, module)| module).collect();
            let scripts = self.owned(OwnerRow::of_placement(id, ordinal as u32), &modules)?;
            if !scripts.is_blank() {
                owners.groups.push(GroupOwner {
                    group: group.blueprint.path(content).to_owned(),
                    at: group.at.into(),
                    yaw: group.yaw.into(),
                    scripts,
                });
            }
        }
        Ok(owners)
    }

    fn commands(&mut self) -> io::Result<()> {
        let content = self.content;
        for (id, command) in content.table::<TerminalCommandDef>().iter() {
            let def = command.script.get(content);
            let inputs = command
                .inputs
                .iter()
                .filter_map(|input| {
                    let variable = def.variables.get(&input.name)?;
                    Some(Input::of(&input.name, variable, input.optional))
                })
                .collect();
            let owner = self.unfilled(command.script, inputs)?;
            self.owner(id.path(content), owner)?;
        }
        Ok(())
    }

    fn unowned(&mut self) -> io::Result<()> {
        let content = self.content;
        let unnamed: Vec<ScriptId> = content
            .ids::<ScriptDef>()
            .filter(|id| !self.named.borrow().contains(id))
            .collect();
        for id in unnamed {
            let inputs = id
                .get(content)
                .variables
                .iter()
                .map(|(name, variable)| Input::of(name, variable, variable.default.is_some()))
                .collect();
            let owner = self.unfilled(id, inputs)?;
            self.owner(id.path(content), owner)?;
        }
        Ok(())
    }

    /// What `script` does, the variables `inputs` names left for whoever runs it to fill.
    fn unfilled(&self, script: ScriptId, inputs: Vec<Input>) -> io::Result<Owner> {
        let open = inputs.iter().map(|input| input.name.clone()).collect();
        let mut scripts = Owned::default();
        self.calling(script, HashMap::new(), open, Vec::new())?
            .into_owned(&mut scripts)?;
        sort_written(&mut scripts.triggers)?;
        Ok(Owner {
            inputs,
            scripts,
            card: Card::default(),
            notices: Vec::new(),
        })
    }

    fn row<Row: ScriptedRow>(&mut self, id: ContentId<Row>) -> io::Result<Owner> {
        let row = OwnerRow::of_row(id);
        let modules: Vec<&ScriptModule> = id
            .get(self.content)
            .modules()
            .iter()
            .filter_map(Row::script)
            .collect();
        Ok(Owner {
            inputs: Vec::new(),
            scripts: self.owned(row, &modules)?,
            card: Card::of(self.content, row),
            notices: Vec::new(),
        })
    }

    fn owned(&mut self, row: OwnerRow, modules: &[&ScriptModule]) -> io::Result<Owned> {
        self.told.insert(row);
        let mut owned = Owned::default();
        for module in modules {
            self.reading(module)?.into_owned(&mut owned)?;
        }
        sort_written(&mut owned.triggers)?;
        owned.saved_conditions = self
            .content
            .built::<Scripts>()
            .may_do(row)
            .reaching::<BlowCondition>()
            .map(|condition| format!("{:016x}", condition.id.0))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(owned)
    }

    /// `module`'s script as its owner runs it, its variables filled.
    fn reading<'b>(&'b self, module: &ScriptModule) -> io::Result<Reading<'b, 'c>> {
        let given = module
            .values
            .iter()
            .map(|(name, value)| Ok((name.clone(), json_of(value)?)))
            .collect::<io::Result<_>>()?;
        self.calling(module.script, given, BTreeSet::new(), Vec::new())
    }

    fn calling<'b>(
        &'b self,
        script: ScriptId,
        given: HashMap<String, Value>,
        open: BTreeSet<String>,
        mut calls: Vec<ScriptId>,
    ) -> io::Result<Reading<'b, 'c>> {
        self.named.borrow_mut().insert(script);
        calls.push(script);
        let def = script.get(self.content);
        let mut values = given;
        for (name, variable) in &def.variables {
            if let Some(default) = &variable.default
                && !open.contains(name)
                && !values.contains_key(name)
            {
                values.insert(name.clone(), json_of(default)?);
            }
            if variable.ty == VariableType::Number
                && let Some(value) = values.get_mut(name)
                && let Some(number) = value.as_f64()
            {
                *value = Value::from(number);
            }
        }
        Ok(Reading {
            book: self,
            path: script.path(self.content),
            nodes: &def.nodes,
            locals: &def.locals,
            state: &def.state,
            camera: def.camera,
            values,
            open,
            calls,
        })
    }

    fn owner(&mut self, path: &str, owner: Owner) -> io::Result<()> {
        if owner.scripts.is_blank() && owner.notices.is_empty() && owner.inputs.is_empty() {
            return Ok(());
        }
        self.file(path, &owner)
    }

    fn file<T: Serialize>(&mut self, path: &str, owner: &T) -> io::Result<()> {
        self.files += 1;
        canonical::write(&file_in(self.folder, path), owner)
    }
}

/// A script as one of its owners runs it.
struct Reading<'b, 'c> {
    book: &'b Book<'c>,
    path: &'b str,
    nodes: &'b BTreeMap<String, Node>,
    locals: &'b BTreeMap<String, ValueType>,
    state: &'b BTreeMap<String, ValueType>,
    camera: DialogueCamera,
    values: HashMap<String, Value>,
    /// The variables whoever runs the script has yet to fill.
    open: BTreeSet<String>,
    /// The scripts running where this one does, itself the last.
    calls: Vec<ScriptId>,
}

/// A variable where a value stands.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariableRead {
    var: String,
}

/// Whether a variable holds a value, where a test stands.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum VariableTest {
    Given { var: String },
}

impl Reading<'_, '_> {
    fn into_owned(self, owned: &mut Owned) -> io::Result<()> {
        for (name, ty) in self.state {
            if !owned.state.iter().any(|slot| slot.name == *name) {
                owned.state.push(Slot {
                    name: name.clone(),
                    r#type: *ty,
                });
            }
        }
        for (event, next) in self.events() {
            let lifted = if event.is::<Activated>() {
                self.traits_from(next)
            } else {
                Vec::new()
            };
            for name in &lifted {
                if let Some(Node::Effect(effect)) = self.nodes.get(*name) {
                    owned.traits.push(self.effect(effect)?);
                }
            }
            let trigger = self.trigger(event, next, &lifted)?;
            if lifted.is_empty() || !trigger.nodes.is_empty() {
                owned.triggers.push(trigger);
            }
        }
        Ok(())
    }

    fn events(&self) -> impl Iterator<Item = (&ScriptEvent, &Arrow)> {
        self.nodes.values().filter_map(|node| match node {
            Node::On { event, next } => Some((event, next)),
            _ => None,
        })
    }

    /// The traits a flow from `next` comes to with nothing on its way to stop it, turn it aside or
    /// bring it back: the owner holds them all from the start, wherever among its steps each
    /// stands.
    fn traits_from<'s>(&'s self, next: &'s Arrow) -> Vec<&'s str> {
        let mut traits = Vec::new();
        let mut passed = BTreeSet::new();
        let mut arrow = next;
        while let Some(name) = arrow.to()
            && let Some(node @ Node::Effect(effect)) = self.nodes.get(name)
            && !node.pauses()
            && self.leading_to(name) == 1
            && passed.insert(name)
        {
            if is_trait(effect) {
                traits.push(name);
            }
            let ways: Vec<&Arrow> = node
                .exits()
                .into_iter()
                .map(|(_, arrow)| arrow)
                .filter(|arrow| !arrow.is_none())
                .collect();
            let [only] = ways[..] else { break };
            arrow = only;
        }
        traits
    }

    fn leading_to(&self, name: &str) -> usize {
        self.nodes
            .values()
            .flat_map(Node::exits)
            .filter(|(_, arrow)| arrow.to() == Some(name))
            .count()
    }

    /// What `event` sets off from `next`, passing over the nodes `lifted` out of it.
    fn trigger(&self, event: &ScriptEvent, next: &Arrow, lifted: &[&str]) -> io::Result<Trigger> {
        let past = |arrow: &Arrow| -> Option<String> {
            let mut to = arrow.to()?;
            while lifted.contains(&to) {
                to = self
                    .nodes
                    .get(to)?
                    .exits()
                    .into_iter()
                    .find_map(|(_, arrow)| arrow.to())?;
            }
            Some(to.to_owned())
        };
        let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
        let mut order: Vec<(&Node, String)> = Vec::new();
        let mut coming: Vec<String> = past(next).into_iter().collect();
        while let Some(name) = coming.pop() {
            if numbers.contains_key(&name) {
                continue;
            }
            let node = self.nodes.get(&name).ok_or_else(|| {
                io::Error::other(format!("{} has no node {name:?} to go on to", self.path))
            })?;
            numbers.insert(name.clone(), order.len());
            order.push((node, name));
            coming.extend(
                node.exits()
                    .into_iter()
                    .rev()
                    .filter_map(|(_, arrow)| past(arrow)),
            );
        }
        let nodes = order
            .iter()
            .enumerate()
            .map(|(number, (node, name))| {
                let leads = node
                    .exits()
                    .into_iter()
                    .filter_map(|(exit, arrow)| {
                        Some(Lead {
                            by: match exit {
                                Exit::Named(name) => Way::Named(name),
                                Exit::Output(at) => Way::Output(at),
                                Exit::Choice(at) => Way::Choice(at),
                            },
                            to: *numbers.get(&past(arrow)?)?,
                        })
                    })
                    .collect();
                Ok(Step {
                    number,
                    does: self.doing(name, node)?,
                    leads,
                })
            })
            .collect::<io::Result<_>>()?;
        let mut on = Kinded::of(event)?;
        self.fill(&mut on.values);
        Ok(Trigger { on, nodes })
    }

    fn doing(&self, name: &str, node: &Node) -> io::Result<Doing> {
        Ok(match node {
            Node::On { .. } => {
                return Err(io::Error::other(format!(
                    "{} goes on to the event {name:?}",
                    self.path
                )));
            }
            Node::If { test, .. } => Doing::If {
                test: self.said(test)?,
            },
            Node::Random { weights, .. } => Doing::Random {
                weights: weights.clone(),
            },
            Node::Repeat { times, at_most, .. } => Doing::Repeat {
                times: self.said(times)?,
                at_most: *at_most,
            },
            Node::Wait {
                seconds, at_most, ..
            } => Doing::Wait {
                seconds: self.said(seconds)?,
                at_most: *at_most,
            },
            Node::Set { values, .. } => Doing::Set {
                values: values
                    .iter()
                    .map(|assignment| {
                        let (slot, name, types) = match &assignment.target {
                            Target::Local(name) => (AssignedSlot::Local, name, self.locals),
                            Target::State(name) => (AssignedSlot::State, name, self.state),
                        };
                        Ok(Assigned {
                            slot,
                            name: name.clone(),
                            r#type: types.get(name).copied(),
                            to: self.said(&assignment.to)?,
                        })
                    })
                    .collect::<io::Result<_>>()?,
            },
            Node::Run {
                script,
                values,
                into,
                ..
            } => Doing::Run {
                into: into.clone(),
                does: self.called(*script, values)?,
            },
            Node::Return { value } => Doing::Return {
                value: value.as_ref().map(|value| self.said(value)).transpose()?,
            },
            Node::Dialogue(talk) => Doing::Dialogue(self.talk(name, talk)?),
            Node::Effect(effect) => Doing::Effect {
                effect: self.effect(effect)?,
                camera: effect.keeps_box().then_some(self.camera),
            },
        })
    }

    /// What calling `script` with `values` runs.
    fn called(&self, script: ScriptId, values: &BTreeMap<String, VarValue>) -> io::Result<Called> {
        if let Some(up) = self
            .calls
            .iter()
            .rev()
            .position(|&running| running == script)
        {
            return Ok(Called::Again(up));
        }
        let given = values
            .iter()
            .map(|(name, value)| Ok((name.clone(), self.said(value)?)))
            .collect::<io::Result<_>>()?;
        let callee = self
            .book
            .calling(script, given, BTreeSet::new(), self.calls.clone())?;
        let mut runs = callee
            .events()
            .map(|(event, next)| callee.trigger(event, next, &[]))
            .collect::<io::Result<Vec<_>>>()?;
        sort_written(&mut runs)?;
        Ok(Called::Runs(runs))
    }

    /// `effect` without its ways on, which its node tells of.
    fn effect(&self, effect: &ScriptEffect) -> io::Result<Kinded> {
        let mut alone = effect.clone();
        for (_, arrow) in alone.outputs_mut() {
            arrow.point(None);
        }
        let mut told = Kinded::of(&alone)?;
        self.fill(&mut told.values);
        Ok(told)
    }

    fn talk(&self, name: &str, talk: &DialogueNode) -> io::Result<Talk> {
        Ok(Talk {
            heard_as: hash(format!("{}\0{name}", self.path).as_bytes()),
            lines: talk
                .lines
                .iter()
                .map(|line| self.line(line))
                .collect::<io::Result<_>>()?,
            choices: talk
                .choices
                .iter()
                .map(|choice| self.offer(choice))
                .collect::<io::Result<_>>()?,
        })
    }

    fn line(&self, line: &DialogueLine) -> io::Result<Line> {
        let line = line
            .downcast_ref::<ScriptLine>()
            .ok_or_else(|| io::Error::other("a dialogue line of a type unknown to the dump"))?;
        Ok(Line {
            by: match line.by {
                Speaker::Npc(npc) => LineSpeaker::Npc(npc.path(self.book.content).to_owned()),
                Speaker::Object => LineSpeaker::Object,
                Speaker::Narrator => LineSpeaker::Narrator,
                Speaker::Character => LineSpeaker::Character,
            },
            gesture: line.gesture.as_ref().map(|gesture| gesture.0.clone()),
            camera: line.camera.unwrap_or(self.camera),
            text: self.spans(&line.text)?,
        })
    }

    fn offer(&self, choice: &Choice) -> io::Result<Offer> {
        let label = choice
            .label
            .downcast_ref::<Vec<ScriptSpan>>()
            .ok_or_else(|| io::Error::other("a choice's label of a type unknown to the dump"))?;
        Ok(Offer {
            label: self.spans(label)?,
            requires: choice
                .requires
                .as_ref()
                .map(|requires| self.said(requires))
                .transpose()?,
            reveal: choice.reveal.iter().map(|reveal| reveal.name()).collect(),
            warn: choice.warn.clone(),
        })
    }

    /// `spans` as they read, those that look alike side by side being one.
    fn spans(&self, spans: &[ScriptSpan]) -> io::Result<Vec<Span>> {
        let mut said: Vec<Span> = Vec::new();
        for span in spans {
            let next = match span {
                ScriptSpan::Text { text, fx } => {
                    let fx = looks(fx)?;
                    if let Some(Span::Text {
                        text: before,
                        fx: worn,
                    }) = said.last_mut()
                        && *worn == fx
                    {
                        before.push_str(text);
                        continue;
                    }
                    Span::Text {
                        text: text.clone(),
                        fx,
                    }
                }
                ScriptSpan::Input(action) => Span::Input(json_of(action)?),
                ScriptSpan::Value { value, fx } => Span::Value {
                    value: self.said(value)?,
                    fx: looks(fx)?,
                },
            };
            said.push(next);
        }
        Ok(said)
    }

    /// `value` as written, its variables filled.
    fn said<T: Serialize>(&self, value: &T) -> io::Result<Value> {
        let mut json = json_of(value)?;
        self.fill(&mut json);
        Ok(json)
    }

    fn fill(&self, json: &mut Value) {
        if json.is_object() {
            if let Ok(VariableRead { var }) = VariableRead::deserialize(&*json) {
                if let Some(value) = self.values.get(&var) {
                    *json = value.clone();
                }
                return;
            }
            if let Ok(VariableTest::Given { var }) = VariableTest::deserialize(&*json) {
                if !self.open.contains(&var) {
                    *json = Value::Bool(self.values.contains_key(&var));
                }
                return;
            }
        }
        match json {
            Value::Array(items) => items.iter_mut().for_each(|item| self.fill(item)),
            Value::Object(fields) => fields.values_mut().for_each(|field| self.fill(field)),
            _ => {}
        }
    }
}

fn looks(fx: &[TextFx]) -> io::Result<Vec<Value>> {
    fx.iter().map(|fx| Ok(json_of(fx)?)).collect()
}

/// Whether `effect` puts something on its owner's actor that holds for as long as the owner does,
/// rather than does something.
fn is_trait(effect: &ScriptEffect) -> bool {
    effect.is::<Boost>()
        || effect.is::<Resist>()
        || effect.is::<Empower>()
        || effect.is::<Ward>()
        || effect.is::<BanActs>()
        || effect.is::<Exempt>()
        || effect.is::<Perceive>()
        || effect.is::<Conceal>()
        || effect.is::<HoldShield>()
        || effect.is::<ShieldGain>()
}

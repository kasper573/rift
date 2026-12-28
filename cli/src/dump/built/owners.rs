//! What everything that does something does: one tree a trigger, as typed nodes numbered in the
//! order a flow comes to them, and what the owner's card says it does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;

use engine::core::content::Content;
use engine::core::content::serial::json_of;
use engine::core::script::lasting::in_line;
use engine::core::script::{
    Arrow, BehavingRow, Choice, DialogueCamera, DialogueLine, DialogueNode, Exit, Lowered,
    LoweredOwners, Node, OwnerRow, RunPart, ScriptEffect, ScriptEvent, Scripts, Target, ValueType,
    VarValue, Variable, VariableType,
};
use engine::core::text::TextFx;
use engine::core::units::Seconds;
use engine::systems::GameSettings;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{self, AreaDef, AreaId, ModuleKey, ObjectShape};
use engine::systems::combat;
use engine::systems::command::TerminalCommandDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::dialogue::text::ScriptText;
use engine::systems::dialogue::{ScriptLine, Speaker};
use engine::systems::item::ItemDef;
use engine::systems::messages::tags::TextRun;
use engine::systems::mount;
use engine::systems::npc::{NpcDef, absence};
use engine::systems::quest::QuestDef;
use engine::systems::shield::effects::{HoldShield, ShieldGain};
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::spawner::{RoundCleared, RoundStarted};
use engine::systems::status::effects::{
    BanActs, Boost, Conceal, Empower, Exempt, Perceive, Resist, Ward,
};
use engine::systems::status::traits::BlowCondition;
use engine::systems::status::{self, StatusEffectDef};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::exact::{Corners, Point, points};
use super::{Kinded, Named, file_in, hash, named, sort_written};
use crate::dump::canonical;

/// Writes everything of `content` that does something into `folder`, each under its own name.
/// Hands back how many it wrote.
pub fn write(content: &Content, folder: &Path) -> io::Result<usize> {
    let mut book = Book {
        content,
        folder,
        told: HashSet::new(),
        files: 0,
    };
    book.rows::<ItemDef>()?;
    book.rows::<SkillDef>()?;
    book.rows::<StatusEffectDef>()?;
    book.mounts()?;
    book.rows::<QuestDef>()?;
    book.rows::<ShopDef>()?;
    book.rows::<RecipeBookDef>()?;
    book.props()?;
    book.npcs()?;
    book.areas()?;
    book.commands()?;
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
    /// By what each is called and where it stands.
    objects: Named<ObjectOwner>,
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
    Within(Vec<Vec<Point>>),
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
    /// A part of a routine done on the way, what it is handed, and what of it is kept, each by its
    /// name there and the name it is kept by.
    RunPart {
        hands: Vec<Handed>,
        keeps: Vec<(String, String)>,
        does: Vec<Trigger>,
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

#[derive(Serialize)]
struct Handed {
    name: String,
    value: Value,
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
    files: usize,
}

impl<'c> Book<'c> {
    fn rows<Row: BehavingRow>(&mut self) -> io::Result<()> {
        for id in self.content.ids::<Row>() {
            let owner = self.row(OwnerRow::of_row(id))?;
            self.owner(id.path(self.content), owner)?;
        }
        Ok(())
    }

    fn mounts(&mut self) -> io::Result<()> {
        for (id, _) in mount::mounts(self.content) {
            let owner = self.row(OwnerRow::of_row(id))?;
            self.owner(id.path(self.content), owner)?;
        }
        Ok(())
    }

    fn npcs(&mut self) -> io::Result<()> {
        let content = self.content;
        let settings = content.try_built::<GameSettings>();
        for (id, def) in content.table::<NpcDef>().iter() {
            let path = id.path(content);
            let mut owner = self.row(OwnerRow::of_row(id))?;
            let own = content.built::<Scripts>().of(OwnerRow::of_row(id));
            for (span, nodes) in absence::notice_scripts(content, id, def, own, settings) {
                let row = OwnerRow::of_notice(id, span);
                let label = content
                    .built::<Scripts>()
                    .of(row)
                    .first()
                    .map_or("", |procedure| procedure.label.as_str());
                let during = (def.away.get(span.0 as usize))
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
                    lowered: None,
                    area: None,
                }
                .into_owned(&mut scripts)?;
                owner.notices.push(Notice { during, scripts });
                self.told.insert(row);
            }
            self.owner(path, owner)?;
        }
        Ok(())
    }

    /// Every prop that does something wherever it stands.
    fn props(&mut self) -> io::Result<()> {
        let content = self.content;
        for (id, prop) in content.table::<PropDef>().iter() {
            let owner = self.row(prop.owner_row(id))?;
            self.owner(id.path(content), owner)?;
        }
        Ok(())
    }

    fn areas(&mut self) -> io::Result<()> {
        let content = self.content;
        for id in content.ids::<AreaDef>() {
            let owners = self.area(id)?;
            if !owners.area.is_blank() || !owners.objects.is_empty() {
                self.file(id.path(content), &owners)?;
            }
        }
        Ok(())
    }

    fn area(&mut self, id: AreaId) -> io::Result<AreaOwners> {
        let content = self.content;
        let placed = area::placed(content, id);
        let mut owners = AreaOwners {
            area: self.owned(OwnerRow::of_area(id), &BTreeSet::new())?,
            objects: Named::new(),
        };
        let mut objects = Vec::new();
        let keys = area::module_keys(content, id);
        for (index, object) in area::objects(placed) {
            let key = keys[index as usize];
            let scripts = self.owned(OwnerRow::of_object(id, key), &BTreeSet::new())?;
            if !scripts.is_blank() {
                let called = object.name.as_deref().or(object.title());
                let at = object.shape.center();
                let called = format!("{} at {:.2}, {:.2}", called.unwrap_or("object"), at.x, at.y);
                let owner = ObjectOwner {
                    name: object.name.clone(),
                    title: object
                        .used
                        .as_ref()
                        .and_then(|used| used.title.as_ref().map(ToString::to_string)),
                    at: match &object.shape {
                        ObjectShape::Point(at) => ObjectPlace::Point((*at).into()),
                        ObjectShape::Rect(rect) => ObjectPlace::Over((*rect).into()),
                        ObjectShape::Outlines(outlines) => {
                            ObjectPlace::Within(outlines.iter().map(points).collect())
                        }
                    },
                    scripts,
                };
                objects.push((called, owner));
            }
        }
        owners.objects = named(objects)?;
        Ok(owners)
    }

    fn commands(&mut self) -> io::Result<()> {
        let content = self.content;
        for (id, command) in content.table::<TerminalCommandDef>().iter() {
            let inputs = (command.inputs.iter())
                .map(|input| {
                    let variable = input.variable().map_err(io::Error::other)?;
                    Ok(Input::of(&input.name, &variable, input.optional))
                })
                .collect::<io::Result<Vec<_>>>()?;
            let open = inputs.iter().map(|input| input.name.clone()).collect();
            let owner = Owner {
                scripts: self.owned(OwnerRow::of_row(id), &open)?,
                inputs,
                card: Card::default(),
                notices: Vec::new(),
            };
            self.owner(id.path(content), owner)?;
        }
        Ok(())
    }

    fn row(&mut self, row: OwnerRow) -> io::Result<Owner> {
        Ok(Owner {
            inputs: Vec::new(),
            scripts: self.owned(row, &BTreeSet::new())?,
            card: Card::of(self.content, row),
            notices: Vec::new(),
        })
    }

    /// What `row` does by the script it has, the inputs `open` left for whoever runs them to
    /// fill.
    fn owned(&mut self, row: OwnerRow, open: &BTreeSet<String>) -> io::Result<Owned> {
        self.told.insert(row);
        let mut owned = Owned::default();
        let mut areas = self.content.ids::<AreaDef>();
        let area = areas.find(|&id| {
            let of = OwnerRow::of_area(id);
            (of.table, of.row) == (row.table, row.row)
        });
        for lowered in self.content.built::<LoweredOwners>().of(row) {
            self.lowered(lowered, open, area)?.into_owned(&mut owned)?;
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

    /// What `lowered` holds as its owner runs it, its inputs filled but for those `open`.
    fn lowered<'b>(
        &'b self,
        lowered: &'b Lowered,
        open: &BTreeSet<String>,
        area: Option<AreaId>,
    ) -> io::Result<Reading<'b, 'c>> {
        let given = (lowered.values.iter())
            .map(|(name, value)| Ok((name.clone(), json_of(value)?)))
            .collect::<io::Result<_>>()?;
        Ok(Reading {
            book: self,
            path: &lowered.label,
            nodes: &lowered.nodes,
            locals: &lowered.locals,
            state: &lowered.state,
            camera: lowered.camera,
            values: filled(&lowered.inputs, given, open)?,
            open: open.clone(),
            lowered: Some(lowered),
            area,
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

/// The values `variables` hold as their owner runs them: those `given`, and what each of the
/// others falls back on, but for those `open`.
fn filled(
    variables: &BTreeMap<String, Variable>,
    given: HashMap<String, Value>,
    open: &BTreeSet<String>,
) -> io::Result<HashMap<String, Value>> {
    let mut values = given;
    for (name, variable) in variables {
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
    Ok(values)
}

/// Nodes as one of their owners runs them: those its script was lowered to, or those the engine
/// wrote for it.
struct Reading<'b, 'c> {
    book: &'b Book<'c>,
    path: &'b str,
    nodes: &'b BTreeMap<String, Node>,
    locals: &'b BTreeMap<String, ValueType>,
    state: &'b BTreeMap<String, ValueType>,
    camera: DialogueCamera,
    values: HashMap<String, Value>,
    /// The inputs whoever runs the nodes has yet to fill.
    open: BTreeSet<String>,
    /// What the nodes were lowered with, where a script was.
    lowered: Option<&'b Lowered>,
    /// The area whose script it is.
    area: Option<AreaId>,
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
        for row in self.lowered.iter().flat_map(|lowered| &lowered.rows) {
            owned.traits.push(self.effect(&row.effect)?);
        }
        for (entry, event, next) in self.events() {
            let lifted = if event.begins() {
                self.traits_from(entry)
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

    fn events(&self) -> impl Iterator<Item = (&str, &ScriptEvent, &Arrow)> {
        self.nodes.iter().filter_map(|(name, node)| match node {
            Node::On { event, next } => Some((name.as_str(), event, next)),
            _ => None,
        })
    }

    /// The traits the owner holds from the start of the state that `entry` begins.
    fn traits_from(&self, entry: &str) -> Vec<&str> {
        let given =
            |name: &str| (!self.open.contains(name)).then(|| self.values.contains_key(name));
        in_line(self.nodes, entry, given)
            .into_iter()
            .filter(|name| {
                matches!(self.nodes.get(*name), Some(Node::Effect(effect)) if is_trait(effect))
            })
            .collect()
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
        if let Some(life) = self.life_of(event)
            && let Value::Object(values) = &mut on.values
        {
            values.insert("life".to_owned(), life.into());
        }
        self.fill(&mut on.values);
        Ok(Trigger { on, nodes })
    }

    /// The life whose round `event` is told of, by its place among its area's modules.
    fn life_of(&self, event: &ScriptEvent) -> Option<usize> {
        let started = event.downcast_ref().map(|RoundStarted { life, .. }| life);
        let cleared = || event.downcast_ref().map(|RoundCleared { life, .. }| life);
        let life = ModuleKey::of_laid(started.or_else(cleared)?.0);
        let keys = area::module_keys(self.book.content, self.area?);
        keys.iter().position(|key| *key == life)
    }

    fn doing(&self, name: &str, node: &Node) -> io::Result<Doing> {
        Ok(match node {
            Node::On { .. } => {
                return Err(io::Error::other(format!(
                    "{} goes on to the event {name:?}",
                    self.path
                )));
            }
            Node::RunPart(RunPart {
                callee,
                hands,
                keeps,
                ..
            }) => {
                let part = self.book.lowered(callee, &self.open, self.area)?;
                let mut does = (part.events())
                    .map(|(_, event, next)| part.trigger(event, next, &[]))
                    .collect::<io::Result<Vec<_>>>()?;
                sort_written(&mut does)?;
                Doing::RunPart {
                    hands: hands
                        .iter()
                        .map(|(name, value)| {
                            Ok(Handed {
                                name: name.clone(),
                                value: self.said(value)?,
                            })
                        })
                        .collect::<io::Result<_>>()?,
                    keeps: keeps.clone(),
                    does,
                }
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
            Node::Dialogue(talk) => Doing::Dialogue(self.talk(name, talk)?),
            Node::Effect(effect) => Doing::Effect {
                effect: self.effect(effect)?,
                camera: effect.keeps_box().then_some(self.camera),
            },
        })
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
        let heard_as = match self.lowered {
            None => format!("{}\0{name}", self.path),
            Some(lowered) => {
                let saved = lowered.called.get(name).map_or(name, String::as_str);
                format!("{}\0{saved}", lowered.identity)
            }
        };
        Ok(Talk {
            heard_as: hash(heard_as.as_bytes()),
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
            .downcast_ref::<ScriptText>()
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

    /// `text` as it reads, words that look alike side by side being one.
    fn spans(&self, text: &ScriptText) -> io::Result<Vec<Span>> {
        let mut said: Vec<Span> = Vec::new();
        for run in text.runs() {
            let (words, fx) = match run {
                TextRun::Words { text, fx } => (text, fx),
                TextRun::Thing { thing, fx } => (text.called(&thing).to_owned(), fx),
                TextRun::Key(action) => {
                    said.push(Span::Input(json_of(&action)?));
                    continue;
                }
                TextRun::Filled { source, fx } => {
                    said.push(Span::Value {
                        value: self.said(&text.named()[source.trim_matches(['{', '}'])])?,
                        fx: looks(&fx)?,
                    });
                    continue;
                }
            };
            let fx = looks(&fx)?;
            match said.last_mut() {
                Some(Span::Text {
                    text: before,
                    fx: worn,
                }) if *worn == fx => {
                    before.push_str(&words);
                }
                _ => said.push(Span::Text { text: words, fx }),
            }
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

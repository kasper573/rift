//! What a command line types into a command's inputs. What an input takes says what may be typed
//! for it and what the terminal suggests.

use crate::core::script::PlaceValue;
use std::collections::BTreeMap;

use bevy_ecs::prelude::*;

use super::TerminalCommandDef;
use crate::core::content::files::name_of;
use crate::core::content::{Content, ContentFile, NamedContent};
use crate::core::math::Pos;
use crate::core::script::VariableType;
use crate::core::script::{Takes, VarValue};
use crate::core::units::{MeterPos, Meters, Storey};
use crate::systems::actor::Name as ActorName;
use crate::systems::area::Place;
use crate::systems::area::{self, AreaDef, AreaId, AreaReads};
use crate::systems::movement::position;
use crate::systems::player::Players;
use crate::systems::player::roster::ServerRoster;
use crate::systems::{GameSettings, messages, visibility};

/// A command line as far as it is typed: the command's name, and once a space ends the name,
/// what follows it cut at each comma.
pub struct TypedCommand<'t> {
    pub name: &'t str,
    pub parts: Vec<&'t str>,
    /// Whether the name is still being typed.
    pub naming: bool,
}

impl<'t> TypedCommand<'t> {
    pub fn of(line: &'t str) -> TypedCommand<'t> {
        match line.split_once(char::is_whitespace) {
            Some((name, rest)) => TypedCommand {
                name,
                parts: rest.split(SEPARATOR).collect(),
                naming: false,
            },
            None => TypedCommand {
                name: line,
                parts: Vec::new(),
                naming: true,
            },
        }
    }
}

/// What parts one input from the next on a command line.
pub const SEPARATOR: char = ',';

/// One input of a command.
pub struct CommandInput<'c> {
    pub name: &'c str,
    pub kind: InputKind,
    pub optional: bool,
    /// Whether it states a default, which a line that leaves it out gives it.
    pub defaulted: bool,
}

/// What a command line types for an input, by what the input takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Integer,
    Number,
    Boolean,
    /// One word, up to the next separator.
    Word,
    /// The rest of the line, separators and all.
    Text,
    /// A file of the table, by the name it shows.
    Row(&'static str),
    /// An area by its name, then where in it: an x and a y, or neither, and the storey there,
    /// or the ground's.
    Place,
    /// A player whose character stands in the sender's world, by name.
    LocalPlayer,
    /// A player wherever on the server they play, by name.
    GlobalPlayer,
}

impl InputKind {
    /// What a command line types for an input that takes `takes`, when it can type it at all.
    pub fn of(takes: Takes) -> Option<InputKind> {
        Some(match takes.ty() {
            VariableType::Integer => InputKind::Integer,
            VariableType::Number => InputKind::Number,
            VariableType::Boolean => InputKind::Boolean,
            VariableType::Text => InputKind::Text,
            VariableType::Name => InputKind::Word,
            VariableType::Row => InputKind::Row(takes.table()?),
            VariableType::Place => InputKind::Place,
            VariableType::LocalPlayer => InputKind::LocalPlayer,
            VariableType::GlobalPlayer => InputKind::GlobalPlayer,
            VariableType::Audio | VariableType::Condition => return None,
        })
    }

    fn slots(self) -> &'static [SlotPart] {
        match self {
            InputKind::Place => &[SlotPart::Whole, SlotPart::X, SlotPart::Y, SlotPart::Storey],
            _ => &[SlotPart::Whole],
        }
    }
}

/// One part of a command line, between two separators: the input it types, and which part of it.
#[derive(Clone, Copy)]
pub struct InputSlot<'i, 'c> {
    pub input: &'i CommandInput<'c>,
    pub part: SlotPart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotPart {
    Whole,
    X,
    Y,
    Storey,
}

impl InputSlot<'_, '_> {
    /// What the part is called where a command's usage is spelled out.
    pub fn name(&self) -> &str {
        match self.part {
            SlotPart::Whole => self.input.name,
            SlotPart::X => "x",
            SlotPart::Y => "y",
            SlotPart::Storey => "storey",
        }
    }

    fn optional(&self) -> bool {
        self.input.optional || self.part != SlotPart::Whole
    }
}

impl CommandInput<'_> {
    /// The input as a command's usage spells it: `<needed>`, `[optional]`.
    pub fn usage(&self) -> String {
        let parts: Vec<String> = slots(std::slice::from_ref(self))
            .iter()
            .map(|slot| {
                if slot.optional() {
                    format!("[{}]", slot.name())
                } else {
                    format!("<{}>", slot.name())
                }
            })
            .collect();
        parts.join(", ")
    }
}

/// The inputs of `command` that a command line can type, in the order it types them.
pub fn inputs(command: &TerminalCommandDef) -> Vec<CommandInput<'_>> {
    command
        .inputs
        .iter()
        .filter_map(|input| {
            Some(CommandInput {
                name: &input.name,
                kind: InputKind::of(input.takes)?,
                optional: input.optional,
                defaulted: input.default.is_some(),
            })
        })
        .collect()
}

/// The parts a command line is made of for `inputs`, in the order they are typed.
pub fn slots<'i, 'c>(inputs: &'i [CommandInput<'c>]) -> Vec<InputSlot<'i, 'c>> {
    inputs
        .iter()
        .flat_map(|input| {
            input
                .kind
                .slots()
                .iter()
                .map(move |&part| InputSlot { input, part })
        })
        .collect()
}

/// Why a command line does not fill a command's inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputRefusal {
    Needs(String),
    Refuses { input: String, value: String },
    TooMany,
}

/// The values `parts` type into `inputs` for `caller`, by the name of each input. An optional
/// input left out is left to its default. An input that takes the rest of the line takes every
/// part from its own on, separators and all, as it was typed.
pub fn bind(
    world: &World,
    caller: Entity,
    inputs: &[CommandInput],
    parts: &[&str],
) -> Result<BTreeMap<String, VarValue>, InputRefusal> {
    let slots = slots(inputs);
    let rest = inputs
        .last()
        .is_some_and(|last| last.kind == InputKind::Text)
        .then(|| slots.len() - 1);
    let joined = rest.map(|from| parts.iter().skip(from).copied().collect::<Vec<_>>());
    let joined = joined.map(|parts| parts.join(&SEPARATOR.to_string()));
    let over = parts.iter().skip(slots.len());
    if rest.is_none() && over.clone().any(|part| !part.trim().is_empty()) {
        return Err(InputRefusal::TooMany);
    }
    let typed = |at: usize| {
        let part = match (&joined, rest) {
            (Some(joined), Some(from)) if at == from => Some(joined.as_str()),
            _ => parts.get(at).copied(),
        };
        part.map(str::trim).filter(|part| !part.is_empty())
    };
    let mut values = BTreeMap::new();
    let mut at = 0;
    for input in inputs {
        let first = at;
        at += input.kind.slots().len();
        let Some(whole) = typed(first) else {
            if input.optional {
                continue;
            }
            return Err(InputRefusal::Needs(input.name.to_owned()));
        };
        let refuses = |value: &str| InputRefusal::Refuses {
            input: input.name.to_owned(),
            value: value.to_owned(),
        };
        let value = match input.kind {
            InputKind::Integer => VarValue::Integer(whole.parse().map_err(|_| refuses(whole))?),
            InputKind::Number => VarValue::Number(whole.parse().map_err(|_| refuses(whole))?),
            InputKind::Boolean => VarValue::Boolean(match whole.to_lowercase().as_str() {
                YES => true,
                NO => false,
                _ => return Err(refuses(whole)),
            }),
            InputKind::Word | InputKind::Text => VarValue::Str(whole.to_owned()),
            InputKind::Row(table) => VarValue::Str(
                options(world, caller, input.kind, SlotPart::Whole)
                    .into_iter()
                    .find(|option| option.text.eq_ignore_ascii_case(whole) || option.key == whole)
                    .map(|option| option.key)
                    .ok_or_else(|| refuses(whole))
                    .inspect(|_| debug_assert!(!table.is_empty()))?,
            ),
            InputKind::LocalPlayer | InputKind::GlobalPlayer => VarValue::Str(
                options(world, caller, input.kind, SlotPart::Whole)
                    .into_iter()
                    .find(|option| option.text.eq_ignore_ascii_case(whole))
                    .map(|option| option.text)
                    .ok_or_else(|| refuses(whole))?,
            ),
            InputKind::Place => {
                let content = world.resource::<Content>();
                let area: AreaId = options(world, caller, input.kind, SlotPart::Whole)
                    .into_iter()
                    .find(|option| option.text.eq_ignore_ascii_case(whole) || option.key == whole)
                    .and_then(|option| content.by_path(&option.key))
                    .ok_or_else(|| refuses(whole))?;
                let at = match (typed(first + 1), typed(first + 2)) {
                    (None, None) => landing(world, content, area),
                    (Some(x), Some(y)) => Pos::new(
                        x.parse().map_err(|_| refuses(x))?,
                        y.parse().map_err(|_| refuses(y))?,
                    ),
                    (None, _) => return Err(InputRefusal::Needs("x".to_owned())),
                    (_, None) => return Err(InputRefusal::Needs("y".to_owned())),
                };
                let storey = match typed(first + 3) {
                    Some(typed) => typed
                        .parse()
                        .ok()
                        .map(Storey)
                        .filter(|&storey| area::load(content, area).floored(at, storey))
                        .ok_or_else(|| refuses(typed))?,
                    None => Storey::GROUND,
                };
                VarValue::Place(PlaceValue::new(Place { area, at, storey }))
            }
        };
        values.insert(input.name.to_owned(), value);
    }
    Ok(values)
}

/// Values of the right types for every input without a default that needs one, and for the
/// optional ones too when `optional_given`, by which the loader checks a command's script
/// compiles: none where a table an input picks from holds no file.
pub fn stand_ins(
    content: &Content,
    inputs: &[CommandInput],
    optional_given: bool,
) -> Option<BTreeMap<String, VarValue>> {
    inputs
        .iter()
        .filter(|input| !input.defaulted && (optional_given || !input.optional))
        .map(|input| {
            let value = match input.kind {
                InputKind::Integer => VarValue::Integer(0),
                InputKind::Number => VarValue::Number(0.0),
                InputKind::Boolean => VarValue::Boolean(false),
                InputKind::Word
                | InputKind::Text
                | InputKind::LocalPlayer
                | InputKind::GlobalPlayer => VarValue::Str(String::new()),
                InputKind::Row(table) => {
                    VarValue::Str(rows(content, table).into_iter().next()?.key)
                }
                InputKind::Place => {
                    VarValue::Place(PlaceValue::new(content.built::<GameSettings>().start))
                }
            };
            Some((input.name.to_owned(), value))
        })
        .collect()
}

/// Something a part of a command line may be: what is typed for it, and what it is besides.
#[derive(Clone, Debug, PartialEq)]
pub struct InputOption {
    pub text: String,
    pub detail: String,
    /// The file the option stands for, where it stands for one.
    key: String,
}

impl InputOption {
    /// The file the option stands for, where it stands for one.
    pub fn file(&self) -> Option<&str> {
        (!self.key.is_empty()).then_some(self.key.as_str())
    }
}

const YES: &str = "yes";
const NO: &str = "no";

/// Everything `caller` may type for the `part` of an input of `kind`, likeliest first: nothing
/// where anything of the right shape will do.
pub fn options(world: &World, caller: Entity, kind: InputKind, part: SlotPart) -> Vec<InputOption> {
    let content = world.resource::<Content>();
    match (kind, part) {
        (InputKind::Row(table), SlotPart::Whole) => rows(content, table),
        (InputKind::Place, SlotPart::Whole) => rows(content, AreaDef::TABLE),
        (InputKind::Boolean, SlotPart::Whole) => [YES, NO]
            .map(|word| InputOption {
                text: word.to_owned(),
                detail: String::new(),
                key: String::new(),
            })
            .to_vec(),
        (InputKind::LocalPlayer, SlotPart::Whole) => players_here(world, caller),
        (InputKind::GlobalPlayer, SlotPart::Whole) => {
            let mut players = players_here(world, caller);
            players.extend(players_elsewhere(world));
            players
        }
        _ => Vec::new(),
    }
}

/// Where a place lands in `area` when a command line names no point of it.
fn landing(world: &World, content: &Content, area: AreaId) -> Pos<Meters> {
    let spawn = content.built::<GameSettings>().start;
    if spawn.area == area {
        spawn.at
    } else {
        AreaReads::in_world(world, area::load(content, area)).fallback_spawn()
    }
}

/// The players whose characters stand in this world and whom `caller` sees, the nearest first.
fn players_here(world: &World, caller: Entity) -> Vec<InputOption> {
    let from = position(world, caller);
    let mut near: Vec<(f64, InputOption)> = world
        .resource::<Players>()
        .0
        .values()
        .filter(|&&character| visibility::sees(world, caller, character))
        .filter_map(|&character| {
            let name = world.get::<ActorName>(character)?.name.clone();
            let away = from
                .zip(position(world, character))
                .map_or(f64::MAX, |(from, at)| from.distance(at).0);
            let detail = if away == f64::MAX {
                String::new()
            } else {
                messages::of(world.resource::<Content>())
                    .command
                    .distance(away.round())
            };
            Some((
                away,
                InputOption {
                    text: name,
                    detail,
                    key: String::new(),
                },
            ))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.text.cmp(&b.1.text)));
    near.into_iter().map(|(_, option)| option).collect()
}

/// The players whose characters stand in the server's other worlds, by name, each with the area
/// they are in.
fn players_elsewhere(world: &World) -> Vec<InputOption> {
    let Some(roster) = world.get_resource::<ServerRoster>() else {
        return Vec::new();
    };
    let content = world.resource::<Content>();
    let here = world.resource::<Players>();
    let mut elsewhere: Vec<InputOption> = Vec::new();
    roster.each(|enrolled, _| {
        if !here.0.contains_key(&enrolled.client) {
            elsewhere.push(InputOption {
                detail: enrolled.area.get(content).shown_name().to_owned(),
                text: enrolled.name.clone(),
                key: String::new(),
            });
        }
    });
    elsewhere.sort_by(|a, b| a.text.cmp(&b.text));
    elsewhere
}

/// The files of `table` a script variable may name, each by the name it shows.
/// Every file of `table`, by the name it shows where its type carries one and by its file name
/// where it doesn't.
fn rows(content: &Content, table: &str) -> Vec<InputOption> {
    let named = crate::systems::registry()
        .shown_names(content, table)
        .unwrap_or_else(|| {
            content
                .table_named(table)
                .map(|rows| {
                    rows.paths()
                        .iter()
                        .map(|path| (path.clone(), name_of(path).to_owned()))
                        .collect()
                })
                .unwrap_or_default()
        });
    let mut rows: Vec<InputOption> = named
        .into_iter()
        .map(|(path, name)| InputOption {
            text: name,
            detail: table.to_owned(),
            key: path,
        })
        .collect();
    rows.sort_by(|a, b| a.text.cmp(&b.text));
    rows
}

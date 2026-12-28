//! Questions about the game itself are answered at once from the client's content rather than on
//! a frame, as a driver planning a walk asks hundreds of them in a row.

use bevy::ecs::entity::Entity;
use bevy::input::keyboard::KeyCode;
use bevy::input::mouse::MouseButton;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::content::ContentId;
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::geometry::Shape;
use crate::core::math::{Pos, PosSchema, Rect, RectSchema, Size, SizeSchema};
use crate::core::units::{Degrees, MeterPos, MeterSize, Meters, Seconds, SquareKm, StoreyPos};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::actor::stance::{self, StanceId};
use crate::systems::actor::{BodyDef, BodyId};
use crate::systems::area::Place;
use crate::systems::area::scenery::expand::SceneryChunk;
use crate::systems::area::terrain::TerrainId;
use crate::systems::area::{
    self, AreaDef, AreaId, AreaReads, AreaWalk, LaidModule, PropId, PropPlacement, StoodLight,
};
use crate::systems::area_instance::AreaInstanceRules;
use crate::systems::input::map::{InputAction, InputBinding, InputMap, KeyModifiers, WheelTurn};
use crate::systems::interface::InterfaceIcon;
use crate::systems::item::{ItemDef, ItemId};
use crate::systems::liquid::LiquidId;
use crate::systems::mount::{self, MountKind};
use crate::systems::movement::{Bodies, WalkLimits};
use crate::systems::npc::{NpcDef, NpcId};
use crate::systems::player::test_character::TestCharacterDef;
use crate::systems::population::Spawns;
use crate::systems::region::RegionId;
use crate::systems::skill::{Rank, SkillDef, SkillId, Targeting};

/// A question for the probe that only a frame of a running client answers, one JSON line each,
/// answered with one JSON line before the next is asked.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum ProbeFrameQuestion {
    /// Answered with a [`super::ProbeSnapshot`] of a frame after the question.
    Snapshot,
    /// Answered with a [`super::ProbeGlance`] at a frame after the question.
    Glance,
    /// The window as drawn a frame after the question, written as a PNG at `path`. Answered with
    /// a boolean: whether it was written.
    Picture { path: std::path::PathBuf },
    /// The frames drawn after frame `since`, as far as they have settled. Answered with
    /// [`super::ProbeFrames`].
    Frames { since: u32 },
    /// Where to rest the pointer to take `of`, anyone or anything a snapshot told of by its id, in
    /// a frame after the question: the pixel of the window a click at takes it rather than
    /// whatever stands in front of it, else the one over where it stands or lies, whatever the
    /// interface draws over it. Answered with a window point, or null once it is gone or shows
    /// nowhere in the window.
    Aim {
        #[schemars(with = "u64")]
        of: Entity,
    },
    /// Where each of `spots` shows in the window, in a frame after the question, to be clicked as
    /// the game reads a click there now: on the floor of its storey, or on the ground's storey
    /// on the ground or on what lies open to the sky (over liquid its surface) while a spot is
    /// aimed or a mount carries the player over it, whatever the interface draws over it.
    /// Answered with a list in the same order, each a [`super::ProbeShown`], or null where the
    /// spot lies out of the window or hidden from the eye.
    Show { spots: Vec<StoreyPos> },
    /// What the client measured of itself beside its frames. With `systems`, every run of every
    /// system is timed from this question until the next, which costs the frames between them:
    /// for telling where their time goes, never for holding them to a frame rate. Answered with
    /// [`super::ProbeMeasures`].
    Measures {
        #[serde(default)]
        systems: bool,
    },
}

/// A question for the probe about the game itself, which `rift ask` answers as well as a client,
/// one JSON line each, answered with one JSON line before the next is asked. Positions are metres
/// on the ground of the area asked about.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum ProbeGameQuestion {
    /// Answered with [`ProbeGame`].
    Game,
    /// Each question in turn, in one line rather than one each. Answered with a list of their
    /// answers, each of its question's kind, in the same order.
    Batch { questions: Vec<ProbeGameQuestion> },
    /// Whether `at` is walkable ground, or for someone `riding` a mount somewhere it goes.
    /// Answered with a boolean.
    Walkable {
        area: AreaId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        riding: Option<BodyId>,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// Whether a walk from `from` reaches `to`, or the way of someone `riding` a mount. Answered
    /// with a boolean.
    Connects {
        area: AreaId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        riding: Option<BodyId>,
        #[schemars(with = "PosSchema")]
        from: Pos<Meters>,
        #[schemars(with = "PosSchema")]
        to: Pos<Meters>,
    },
    /// The corners of the walk from `from` to `to`, or of the way of someone `riding` a mount, or
    /// null where none reaches. Answered with a list of positions.
    Route {
        area: AreaId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        riding: Option<BodyId>,
        #[schemars(with = "PosSchema")]
        from: Pos<Meters>,
        #[schemars(with = "PosSchema")]
        to: Pos<Meters>,
    },
    /// The walkable ground nearest `at`, or the nearest place someone `riding` a mount goes, or
    /// null. Answered with a position.
    Nearest {
        area: AreaId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        riding: Option<BodyId>,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// The walkable ground nearest `goal` that a walk from `from` reaches, or the way of someone
    /// `riding` a mount, searched along rings `spacing` apart, or null. Answered with a position.
    ReachableNear {
        area: AreaId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        riding: Option<BodyId>,
        #[schemars(with = "PosSchema")]
        from: Pos<Meters>,
        #[schemars(with = "PosSchema")]
        goal: Pos<Meters>,
        spacing: Meters,
    },
    /// Whether `at` lies in a safe zone. Answered with a boolean.
    Safe {
        area: AreaId,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// Whether the terrain at `at` lays a picture of its own over the ground. Answered with a
    /// boolean.
    Pictured {
        area: AreaId,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// The liquid at `at`. Answered with [`ProbeLiquid`].
    Liquid {
        area: AreaId,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// The terrain the ground at `at` is painted with. Answered with the terrain, or null where
    /// the area names none for it.
    Terrain {
        area: AreaId,
        #[schemars(with = "PosSchema")]
        at: Pos<Meters>,
    },
    /// The props standing within `within` of the area's ground: those its scene places and
    /// scatters, and those its terrains grow. Answered with a list of [`ProbeStanding`], or null
    /// for more ground than [`STANDING_ASKED_AT_MOST`].
    Standing {
        area: AreaId,
        #[schemars(with = "RectSchema")]
        within: Rect<Meters>,
    },
}

/// The most ground a question about what stands takes in: an answer lists every prop on it.
pub const STANDING_ASKED_AT_MOST: SquareKm = SquareKm(1.0);

/// A prop standing in an area, as it stands there.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ProbeStanding {
    pub prop: PropId,
    #[schemars(with = "PosSchema")]
    pub at: Pos<Meters>,
    pub yaw: Degrees,
    pub scale: f32,
    /// How wide it lies over the ground along its wider side, at its scale.
    pub across: Meters,
    /// How tall it stands over the ground, at its scale and with its foot's rise.
    pub tall: Meters,
}

/// The liquid at a point of an area: the height of the ground, which liquid lies over it and the
/// height of its surface, or null for both where the ground lies dry, how deep the liquid lies
/// there, and the share of their pace someone wading through keeps in it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ProbeLiquid {
    pub ground: Meters,
    pub liquid: Option<LiquidId>,
    pub surface: Option<Meters>,
    pub depth: Meters,
    pub pace: f32,
}

/// The game's things: where each is, area by area, and what a player comes to know of them.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeGame {
    /// Where the game starts a new player.
    pub initial_spawn: Place,
    /// The characters a game server that hands out test characters plays.
    pub test_characters: Vec<ContentId<TestCharacterDef>>,
    /// How far apart bodies keep on the ground.
    pub spacing: Meters,
    /// How far from where a walker stands, in a straight line, any walk may be headed.
    pub walk_destination_radius: Meters,
    /// The longest any one walk may be, winding included.
    pub walk_distance_cap: Meters,
    pub areas: Vec<ProbeArea>,
    /// The names of the keys and buttons bound to each input action, the first the one a player
    /// is told of.
    pub bindings: Vec<ProbeBindings>,
    pub npcs: Vec<ProbeNpc>,
    pub items: Vec<ProbeItem>,
    pub skills: Vec<ProbeSkill>,
    pub mounts: Vec<ProbeMount>,
    /// The images the interface shows its own icons with, by the icons' names.
    pub interface_icons: Vec<ProbeInterfaceIcon>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeInterfaceIcon {
    pub name: String,
    pub image: String,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeNpc {
    pub npc: NpcId,
    pub name: String,
    /// What it's listed as holding, whether or not its body has the hands to show it.
    pub held: Vec<ItemId>,
    pub body: BodyId,
    /// The body its own is based on, which its clips and its pieces come from.
    pub based_on: Option<BodyId>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeItem {
    pub item: ItemId,
    pub name: String,
    /// The image the interface shows it by.
    pub icon: String,
    /// The stance holding it in a hand puts its holder in, for an item a hand can show.
    pub stance: Option<StanceId>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeSkill {
    pub skill: SkillId,
    pub name: String,
    pub target: Targeting,
    /// How far away what it is aimed at may be at its first rank, for a skill that says.
    pub range: Option<Meters>,
    /// The ground it covers at its first rank, for a skill that covers any.
    pub area: Option<Shape>,
    pub max_targets: Option<u32>,
}

/// A mount of the game: how it travels and so where it goes, how far off it its rider steps, and
/// the skills that call it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeMount {
    pub mount: BodyId,
    pub name: String,
    pub kind: MountKind,
    pub reach: Meters,
    pub called_by: Vec<SkillId>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeArea {
    pub area: AreaId,
    pub name: String,
    #[schemars(with = "SizeSchema")]
    pub size: Size<Meters>,
    /// The townsfolk who live here, each where they stand at home.
    pub residents: Vec<ProbeResident>,
    /// What the area keeps standing by a count: its spawners, and the populations laid in it as
    /// a counted patch, each over its own ground.
    pub spawners: Vec<ProbeSpawner>,
    /// The objects that carry a name, each at its middle.
    pub objects: Vec<ProbeNamedObject>,
    /// The props the area's scene places one by one: those a scatter or a stand strews are left
    /// out, as they stand wherever their seed has them.
    pub props: Vec<ProbeProp>,
    #[schemars(with = "Vec<PosSchema>")]
    pub lights: Vec<Pos<Meters>>,
    /// What the area asks of those inside, where it is only ever entered as an instance.
    pub instance: Option<AreaInstanceRules>,
    /// The parts its makers named, outermost first.
    pub regions: Vec<ProbeRegion>,
}

/// A part of an area its makers named: by its name, the name of the region it lies in, a spot well inside it, and the box its border lies in.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeRegion {
    pub name: String,
    pub within: Option<String>,
    #[schemars(with = "PosSchema")]
    pub inside: Pos<Meters>,
    #[schemars(with = "RectSchema")]
    pub bounds: Rect<Meters>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeResident {
    pub npc: NpcId,
    #[schemars(with = "PosSchema")]
    pub at: Pos<Meters>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeSpawner {
    /// The name the area's scripts hear it by.
    pub name: Option<String>,
    /// What it spawns, one population at a time, numbered from 1 in this order.
    pub populations: Vec<ProbePopulation>,
    /// Whether it spawns nothing until something wakes it.
    pub dormant: bool,
    #[schemars(with = "RectSchema")]
    pub over: Rect<Meters>,
    /// Whether what it keeps lives afloat on liquid rather than on the ground.
    pub afloat: bool,
}

/// One population of a spawner.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbePopulation {
    /// What an entry may be, each as likely as its share among the others.
    pub spawns: Vec<ProbeSpawnShare>,
    /// How many it spawns in all; endless without one.
    pub size: Option<u32>,
    pub max_spawned_at_once: u32,
    /// How long a freed entry stays empty; never filled again without one.
    pub respawn: Option<Seconds>,
}

/// One thing a spawner's entries may be, and its share among the others.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeSpawnShare {
    pub what: Spawns,
    pub share: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeNamedObject {
    pub name: String,
    #[schemars(with = "PosSchema")]
    pub at: Pos<Meters>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeProp {
    pub prop: PropId,
    #[schemars(with = "PosSchema")]
    pub at: Pos<Meters>,
    /// How tall it stands over the ground, as it is placed.
    pub tall: Meters,
    /// Whether it fades out of the way of the camera's view of the player.
    pub fades: bool,
    /// Whether light shines through any of its materials.
    pub translucent: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeBindings {
    pub action: InputAction,
    pub bindings: Vec<ProbeBinding>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct ProbeBinding {
    /// What the player is told of it.
    pub name: String,
    pub gesture: ProbeGesture,
}

/// How a binding is made, with `held` the modifier keys held down while making it. Keys go by the
/// names bevy's `KeyCode` gives them: `KeyI`, `Digit1`, `Space`.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(tag = "gesture", rename_all = "snake_case")]
pub enum ProbeGesture {
    Key {
        #[schemars(with = "String")]
        key: KeyCode,
        held: KeyModifiers,
    },
    AnyKey,
    /// Pressed down, without waiting for its release.
    Press {
        button: ProbeButton,
        held: KeyModifiers,
    },
    Click {
        button: ProbeButton,
        times: u8,
        held: KeyModifiers,
    },
    Drag {
        button: ProbeButton,
        held: KeyModifiers,
    },
    /// The wheel turned a notch, with the pointer on what it is meant for.
    Wheel {
        turn: WheelTurn,
        held: KeyModifiers,
    },
}

/// A mouse button, as bevy's `MouseButton` names it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}

impl From<MouseButton> for ProbeButton {
    fn from(button: MouseButton) -> ProbeButton {
        match button {
            MouseButton::Left => ProbeButton::Left,
            MouseButton::Right => ProbeButton::Right,
            MouseButton::Middle => ProbeButton::Middle,
            MouseButton::Back => ProbeButton::Back,
            MouseButton::Forward => ProbeButton::Forward,
            MouseButton::Other(other) => ProbeButton::Other(other),
        }
    }
}

impl From<InputBinding> for ProbeGesture {
    fn from(binding: InputBinding) -> ProbeGesture {
        match binding {
            InputBinding::Key(gesture) => ProbeGesture::Key {
                key: gesture.key,
                held: gesture.modifiers,
            },
            InputBinding::AnyKey => ProbeGesture::AnyKey,
            InputBinding::Mouse { button, modifiers } => ProbeGesture::Press {
                button: button.into(),
                held: modifiers,
            },
            InputBinding::Click(gesture) => ProbeGesture::Click {
                button: gesture.button.into(),
                times: gesture.times.into(),
                held: gesture.modifiers,
            },
            InputBinding::Drag(gesture) => ProbeGesture::Drag {
                button: gesture.button.into(),
                held: gesture.modifiers,
            },
            InputBinding::Wheel(gesture) => ProbeGesture::Wheel {
                turn: gesture.turn,
                held: gesture.modifiers,
            },
        }
    }
}

/// What the game answers to the questions a driver asks one after another, each as the line the
/// probe answers with. The game as a whole is told as it was last worked out while the content
/// stays the same.
#[derive(Default)]
pub struct GameAnswers {
    game: Option<(Content, Value)>,
}

impl GameAnswers {
    pub fn answer(
        &mut self,
        content: &Content,
        question: &ProbeGameQuestion,
        off: &OffFrame,
    ) -> String {
        let (answer, _) = with_content(ContentScope::of(content), || {
            answer_in_scope(content, question, self, off)
        });
        answer.to_string()
    }
}

fn answer_in_scope(
    content: &Content,
    question: &ProbeGameQuestion,
    answers: &mut GameAnswers,
    off: &OffFrame,
) -> Value {
    match question {
        ProbeGameQuestion::Game => match &answers.game {
            Some((known, answer)) if known.is(content) => answer.clone(),
            _ => {
                let answer = json(&game(content, off));
                answers.game = Some((content.clone(), answer.clone()));
                answer
            }
        },
        ProbeGameQuestion::Batch { questions } => Value::Array(
            questions
                .iter()
                .map(|question| answer_in_scope(content, question, answers, off))
                .collect(),
        ),
        &ProbeGameQuestion::Walkable { area, riding, at } => {
            json(&walk(content, area, riding, off).is_some_and(|walk| walk.walkable(at)))
        }
        &ProbeGameQuestion::Connects {
            area,
            riding,
            from,
            to,
        } => json(&route(content, (area, riding), (from, to), off).is_some()),
        &ProbeGameQuestion::Route {
            area,
            riding,
            from,
            to,
        } => json(&route(content, (area, riding), (from, to), off)),
        &ProbeGameQuestion::Nearest { area, riding, at } => {
            json(&walk(content, area, riding, off).and_then(|walk| walk.nearest(at)))
        }
        &ProbeGameQuestion::ReachableNear {
            area,
            riding,
            from,
            goal,
            spacing,
        } => {
            let reached = walk(content, area, riding, off).and_then(|walk| {
                let from = walk.nearest(from)?;
                walk.nearest_where(goal, spacing, |point| walk.connects(from, point))
            });
            json(&reached)
        }
        &ProbeGameQuestion::Safe { area, at } => json(&area::load(content, area).safe(at)),
        &ProbeGameQuestion::Pictured { area, at } => json(&pictured(content, area, at, off)),
        &ProbeGameQuestion::Liquid { area, at } => json(&liquid(content, area, at, off)),
        &ProbeGameQuestion::Terrain { area, at } => json(&terrain(content, area, at, off)),
        &ProbeGameQuestion::Standing { area, within } => {
            json(&standing(content, area, within, off))
        }
    }
}

fn json(value: &impl Serialize) -> Value {
    serde_json::to_value(value).expect("a serializable answer")
}

fn game(content: &Content, off: &OffFrame) -> ProbeGame {
    let inputs = InputMap::new(content);
    ProbeGame {
        initial_spawn: content.built::<GameSettings>().start,
        test_characters: content.ids::<TestCharacterDef>().collect(),
        spacing: Bodies::of(content)
            .expect("a game that loaded knows its bodies")
            .spacing(),
        walk_destination_radius: content.built::<GameSettings>().walk_destination_radius,
        walk_distance_cap: content.built::<GameSettings>().walk_distance_cap,
        areas: content
            .ids::<AreaDef>()
            .map(|area| area_of(content, area, off))
            .collect(),
        bindings: <InputAction as strum::VariantArray>::VARIANTS
            .iter()
            .map(|&action| ProbeBindings {
                action,
                bindings: inputs
                    .bindings(action)
                    .iter()
                    .map(|binding| ProbeBinding {
                        name: binding.name(inputs.words()),
                        gesture: (*binding).into(),
                    })
                    .collect(),
            })
            .collect(),
        npcs: content
            .ids::<NpcDef>()
            .map(|npc| npc_of(content, npc))
            .collect(),
        items: content
            .ids::<ItemDef>()
            .map(|item| ProbeItem {
                item,
                name: item.get(content).name.to_string(),
                icon: item.get(content).icon.path(),
                stance: stance::of_item(content, item),
            })
            .collect(),
        skills: content
            .ids::<SkillDef>()
            .map(|skill| {
                let def = skill.get(content);
                ProbeSkill {
                    skill,
                    name: def.name.to_string(),
                    target: skill.targeting(content),
                    range: def.range_at(Rank::FIRST),
                    area: skill.shape_at(content, Rank::FIRST),
                    max_targets: def.max_targets,
                }
            })
            .collect(),
        mounts: mount::mounts(content)
            .map(|(mount, ridden)| ProbeMount {
                mount,
                name: ridden.name.to_string(),
                kind: MountKind::from(ridden.travels),
                reach: ridden.reach,
                called_by: mount::callers(content, mount),
            })
            .collect(),
        interface_icons: <InterfaceIcon as strum::VariantArray>::VARIANTS
            .iter()
            .map(|&icon| ProbeInterfaceIcon {
                name: <&str>::from(icon).to_owned(),
                image: icon.picture(content).path(),
            })
            .collect(),
    }
}

fn npc_of(content: &Content, npc: NpcId) -> ProbeNpc {
    let def = npc.get(content);
    let body = def.appearance(content).body;
    ProbeNpc {
        npc,
        name: def.name.to_string(),
        held: def.held.clone(),
        body,
        based_on: content.table::<BodyDef>().based_on(body),
    }
}

fn area_of(content: &Content, id: AreaId, off: &OffFrame) -> ProbeArea {
    let area = area::load(content, id);
    let residents = area::modules(content, id)
        .filter_map(|module| match module {
            LaidModule::Resident(resident) => Some(ProbeResident {
                npc: resident.npc,
                at: resident.at,
            }),
            _ => None,
        })
        .collect();
    let spawners = area
        .all_stocked()
        .map(|(_, stocked)| {
            let spawner = &stocked.spawner;
            ProbeSpawner {
                name: spawner.name.clone(),
                populations: spawner
                    .populations
                    .iter()
                    .map(|wave| {
                        let population = &wave.population;
                        ProbePopulation {
                            spawns: population
                                .spawns
                                .iter()
                                .map(|share| ProbeSpawnShare {
                                    what: share.what,
                                    share: share.share,
                                })
                                .collect(),
                            size: wave.size,
                            max_spawned_at_once: wave.max_spawned_at_once,
                            respawn: population.respawn,
                        }
                    })
                    .collect(),
                dormant: spawner.dormant,
                over: stocked.ground.bounds,
                afloat: spawner.afloat(),
            }
        })
        .collect();
    let objects = area::objects(area::placed(content, id))
        .filter_map(|(_, object)| {
            Some(ProbeNamedObject {
                name: object.name.clone()?,
                at: object.shape.center(),
            })
        })
        .collect();
    let props = area
        .placed_props()
        .map(|placement| {
            let prop = placement.prop.get(content);
            let top = prop.info(content).map_or(0.0, |model| model.bounds.max.y);
            ProbeProp {
                prop: placement.prop,
                at: placement.at,
                tall: Meters(
                    (f64::from(top) * f64::from(placement.scale)
                        + over_ground(area.whole(off), placement).0)
                        .max(0.0),
                ),
                fades: prop.fade,
                translucent: prop
                    .materials
                    .values()
                    .any(|material| material.get(content).translucency > 0.0),
            }
        })
        .collect();
    let shaped = &area.regions;
    let mut ids: Vec<RegionId> = shaped.ids().collect();
    ids.sort_by_key(|&region| shaped.depth(region));
    let regions = ids
        .into_iter()
        .map(|region| ProbeRegion {
            name: shaped.name(region).to_owned(),
            within: shaped
                .within(region)
                .map(|within| shaped.name(within).to_owned()),
            inside: shaped.inside(region),
            bounds: shaped.bounds(region),
        })
        .collect();
    let lights = area.parts.every::<StoodLight>().into_iter();
    ProbeArea {
        area: id,
        name: id.get(content).name.to_string(),
        size: area.size,
        residents,
        spawners,
        objects,
        props,
        lights: lights.map(|(_, lit)| lit.light.at).collect(),
        instance: id.get(content).private.clone(),
        regions,
    }
}

/// The corners of the walk from `from` to `to` in the area, `to` last, as a walker or someone
/// `riding` a mount walks it: none where no walk within the game's limits leads there.
fn route(
    content: &Content,
    (id, riding): (AreaId, Option<BodyId>),
    (from, to): (Pos<Meters>, Pos<Meters>),
    off: &OffFrame,
) -> Option<Vec<Pos<Meters>>> {
    let limits = WalkLimits::of(content);
    if !limits.may_head(from, to) {
        return None;
    }
    let corners = walk(content, id, riding, off)?.route(from, to)?;
    let length: f64 = std::iter::once(from)
        .chain(corners.iter().copied())
        .zip(corners.iter().copied())
        .map(|(a, b)| a.distance(b).0)
        .sum();
    (length <= limits.distance_cap.0).then_some(corners)
}

/// Where a walker goes in the area, or someone `riding` a mount: none for a mount the area bars
/// or has no liquid for.
fn walk<'a>(
    content: &'a Content,
    id: AreaId,
    riding: Option<BodyId>,
    off: &'a OffFrame,
) -> Option<AreaWalk<'a>> {
    let on = area::load(content, id).whole(off);
    match riding {
        Some(mount) => {
            let travels = mount.get(content).ridden.as_ref()?.travels;
            mount::walk_in(content, (id, on), travels)
        }
        None => Some(on.walk()),
    }
}

fn liquid(content: &Content, id: AreaId, at: Pos<Meters>, off: &OffFrame) -> ProbeLiquid {
    let area = area::load(content, id);
    let on = area.whole(off);
    ProbeLiquid {
        ground: on.heights.height_at(at),
        liquid: on.lying_at(at).map(|lying| lying.liquid),
        surface: on.liquid.surface_over(on.heights, at),
        depth: on.liquid.depth_at(on.heights, at),
        pace: on.pace_at(content, at),
    }
}

fn terrain(content: &Content, id: AreaId, at: Pos<Meters>, off: &OffFrame) -> Option<TerrainId> {
    let area = area::load(content, id);
    area.terrains
        .get(usize::from(area.whole(off).laid().at(at)))
        .copied()
}

fn standing(
    content: &Content,
    id: AreaId,
    within: Rect<Meters>,
    off: &OffFrame,
) -> Option<Vec<ProbeStanding>> {
    if within.area() / 1_000_000.0 > f64::from(STANDING_ASKED_AT_MOST.0) {
        return None;
    }
    let area = area::load(content, id);
    let chunks = SceneryChunk::within(area.size.bounds(), within).into_iter();
    let grown: Vec<_> = chunks.map(|chunk| area.grown_in(chunk, off)).collect();
    let grown = grown.iter().flat_map(|grown| &grown.props);
    let grown = grown.map(|grown| grown.placed.clone());
    let standing = area
        .props_within(within)
        .into_iter()
        .chain(grown)
        .filter(|placed| within.contains(placed.at))
        .map(|placed| {
            let (across, top) =
                placed
                    .prop
                    .get(content)
                    .info(content)
                    .map_or((0.0, 0.0), |model| {
                        let spread = model.bounds.max - model.bounds.min;
                        (spread.x.max(spread.z), model.bounds.max.y)
                    });
            let scale = f64::from(placed.scale);
            ProbeStanding {
                prop: placed.prop,
                at: placed.at,
                yaw: placed.yaw,
                scale: placed.scale,
                across: Meters(f64::from(across) * scale),
                tall: Meters(
                    (f64::from(top) * scale + over_ground(area.whole(off), &placed).0).max(0.0),
                ),
            }
        })
        .collect();
    Some(standing)
}

fn pictured(content: &Content, id: AreaId, at: Pos<Meters>, off: &OffFrame) -> bool {
    let area = area::load(content, id);
    area.terrains
        .get(usize::from(area.whole(off).laid().at(at)))
        .is_some_and(|terrain| terrain.get(content).picture.is_some())
}

/// How far over the ground under its middle `placed`'s foot stands in `area`.
fn over_ground(on: AreaReads<'_>, placed: &PropPlacement) -> Meters {
    let surfaces = on.area().snap_surfaces();
    let foot = surfaces.stand((on.heights, on.liquid), placed).foot;
    Meters(foot.0 - on.heights.height_at(placed.at).0)
}

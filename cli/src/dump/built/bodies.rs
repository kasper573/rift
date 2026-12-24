//! Every body as it moves and looks: what plays for each thing it does in each stance, what those
//! clips are, and what each choice of its look puts on it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use engine::core::content::Content;
use engine::core::content::ModelRef;
use engine::core::content::gltf::{ClipKeys, ClipLibrary, Keys, NodeTree};
use engine::core::content::serial::json_of;
use engine::core::render::world::body::Skin;
use engine::core::script::{Node, ScriptDef};
use engine::core::units::{Degrees, Meters, MetersPerSec, Millis, Seconds};
use engine::systems::actor::appearance::{self, Appearance};
use engine::systems::actor::body::{BodyDef, BodyId, ENGINE_PLAYS, SizeRange};
use engine::systems::actor::look::{self, LookChoice, LookOption, LookOptionOf};
use engine::systems::actor::model::ActorModel;
use engine::systems::actor::playing::Motion;
use engine::systems::actor::skeleton::{
    self, ClipName, GestureName, Hand, KeptTo, Layer, MoveName, PlayName, Times,
};
use engine::systems::actor::stance::StanceId;
use engine::systems::actor::{Action, PieceId, Pieces, Pose};
use engine::systems::dialogue::line::ScriptLine;
use engine::systems::emote::EmoteRow;
use engine::systems::messages;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;
use strum::VariantArray;

use super::exact::{Exact, each};
use super::{file_in, hash};
use crate::dump::canonical;

/// Writes every body of `content`, loaded from the folder `game`, into `folder`. Hands back how
/// many.
pub fn write(content: &Content, game: &Path, folder: &Path) -> io::Result<usize> {
    let keys = ClipHashes::read(content, game)?;
    let bodies = content.table::<BodyDef>();
    let gestures = gestures_asked(content);
    for (id, _) in bodies.iter() {
        canonical::write(
            &file_in(folder, id.path(content)),
            &Body::of(content, id, &keys, &gestures)?,
        )?;
    }
    Ok(bodies.len())
}

#[derive(Serialize)]
struct Body {
    based_on: Option<String>,
    radius: Meters,
    height: Meters,
    scale: f32,
    airborne: bool,
    joints: Vec<Joint>,
    hands: Vec<HandHeld>,
    /// What it plays with nothing in its hands to stand by, then in each stance it has cells for.
    stances: Vec<Stance>,
    /// Every clip it plays, by name.
    clips: Vec<PlayedClip>,
    moves_beyond_clips: Vec<Moving>,
    easing: Easing,
    /// What it is drawn as with nothing on.
    pieces: Vec<Piece>,
    tints: Vec<Tint>,
    look: Vec<LookOffer>,
    effects: Vec<Plays>,
}

#[derive(Serialize)]
struct Joint {
    name: String,
    parent: Option<String>,
    translation: Vec<Exact>,
    rotation: Vec<Exact>,
    scale: Vec<Exact>,
}

#[derive(Serialize)]
struct HandHeld {
    label: String,
    joint: String,
    offset: [Meters; 3],
    turn: [Degrees; 3],
    mirrored: bool,
    strap: Option<Strap>,
    clasp: Option<Clasp>,
    chest: Option<String>,
}

#[derive(Serialize)]
struct Strap {
    /// The joint the hand hangs from.
    arm: Option<String>,
    clip: ClipOfFile,
}

#[derive(Serialize)]
struct Clasp {
    clip: ClipOfFile,
    fingers: Vec<String>,
}

#[derive(Serialize)]
struct Stance {
    stance: Option<String>,
    plays: Vec<Cell>,
    /// The gaits it covers ground in, with how fast each does at its own size.
    gaits: Vec<Gait>,
}

#[derive(Serialize)]
struct Gait {
    gait: Value,
    speed: MetersPerSec,
}

/// What plays for one thing a body does.
#[derive(Serialize)]
struct Cell {
    does: Does,
    clips: Vec<Picked>,
    turns: Turns,
    at_least: u32,
    at_most: u32,
    joins: Vec<Join>,
}

/// How a body picks among the clips of a cell.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Turns {
    Random,
    InTurn,
}

/// Where in a looping clip a body begins.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum LoopStart {
    Anywhere,
    AtStart,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Does {
    Action(Value),
    Pose(Value),
    Begin(Value),
    End(Value),
    Move(String),
    Gesture(String),
}

#[derive(Serialize)]
struct Picked {
    #[serde(flatten)]
    clip: ClipOfFile,
    /// The part of the body it is kept to.
    part: Option<Part>,
    lasts: Seconds,
    lands: Seconds,
    /// The ground it covers at its own speed.
    pace: Option<MetersPerSec>,
}

#[derive(Serialize)]
struct Part {
    /// The joints it begins at, each with all under it.
    joints: Vec<String>,
}

#[derive(Serialize)]
struct Join {
    from: ClipOfFile,
    to: ClipOfFile,
    by: ClipOfFile,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct ClipOfFile {
    clip: String,
    file: String,
}

#[derive(Serialize)]
struct PlayedClip {
    #[serde(flatten)]
    clip: ClipOfFile,
    /// A hash of how it moves every joint of the rig it was made on.
    keys: String,
    lasts: Seconds,
    /// The joints of ours each joint of the rig it was made on moves, where that isn't ours.
    moves: Option<BTreeMap<String, String>>,
    marks: Vec<Mark>,
    pace: Option<MetersPerSec>,
}

#[derive(Serialize)]
struct Mark {
    at: Millis,
    step: bool,
    lands: bool,
    sound: Option<String>,
}

#[derive(Serialize)]
struct Moving {
    #[serde(flatten)]
    how: Movement,
    during: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Movement {
    Feet {
        legs: Vec<Vec<String>>,
        gait: Value,
        stride: Meters,
        lift: Meters,
        step: Seconds,
        lead: f32,
        most_rise: Meters,
        most_pitch: f32,
        most_roll: f32,
        settle: Seconds,
    },
    Chain {
        from: String,
        follow: bool,
        stiffness: f32,
        drag: f32,
        gravity: f32,
    },
    Wave {
        from: String,
        amplitude: f32,
        hertz: f32,
        lag: f32,
    },
    Squash {
        joint: String,
        by_speed: f32,
        on_step: f32,
        ease: Seconds,
        most: f32,
    },
    Carry {
        from: String,
        clip: ClipOfFile,
        stance: String,
        ease: Seconds,
    },
}

#[derive(Serialize)]
struct Easing {
    turn: Seconds,
    crossfade: Seconds,
    rest: Seconds,
    shift: Seconds,
    clasp: Seconds,
    curve: Value,
    loops_start: LoopStart,
}

/// A mesh the body is drawn with, and what it is painted with.
#[derive(Clone, PartialEq, Serialize)]
struct Piece {
    mesh: String,
    paint: Option<Paint>,
}

#[derive(Clone, PartialEq, Serialize)]
struct Paint {
    base: String,
    layers: Vec<PaintLayer>,
}

#[derive(Clone, PartialEq, Serialize)]
struct PaintLayer {
    mask: String,
    color: [u8; 3],
    metal: bool,
}

#[derive(Serialize)]
struct Tint {
    name: String,
    label: String,
    color: [u8; 3],
    metal: bool,
}

#[derive(Serialize)]
struct LookOffer {
    key: String,
    label: String,
    #[serde(flatten)]
    offers: Offers,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Offers {
    Bodies(Vec<String>),
    Parts(Vec<PartChoice>),
    Colors { tint: String, swatches: Vec<Swatch> },
    Sizes { least: f32, most: f32 },
}

/// What picking a part changes of what the body is drawn as with nothing on.
#[derive(Serialize)]
struct PartChoice {
    /// None for the body's own.
    part: Option<String>,
    puts_on: Vec<Piece>,
    takes_off: Vec<String>,
}

#[derive(Serialize)]
struct Swatch {
    label: String,
    color: [u8; 3],
}

#[derive(Serialize)]
struct Plays {
    effect: String,
    on: Value,
    fill: BTreeMap<String, Value>,
}

/// What plays as a gesture, which gives way to idling where a body has none: every play an emote or a
/// line of a dialogue asks for.
fn gestures_asked(content: &Content) -> BTreeSet<PlayName> {
    let emotes = content.table::<EmoteRow>().rows();
    let emotes = emotes.map(|emote| emote.plays.clone());
    let nodes = content.table::<ScriptDef>().rows();
    let nodes = nodes.flat_map(|script| script.nodes.values());
    let lines = nodes.flat_map(|node| match node {
        Node::Dialogue(talk) => talk.lines.as_slice(),
        _ => &[],
    });
    let gestures = lines
        .filter_map(|line| line.downcast_ref::<ScriptLine>()?.gesture.as_ref())
        .map(PlayName::from);
    emotes.chain(gestures).collect()
}

/// A hash of the keys of every clip some body plays, by its file and its place there.
struct ClipHashes(HashMap<(ModelRef, usize), String>);

impl ClipHashes {
    /// Reads each glTF file once, however many of its clips play.
    fn read(content: &Content, game: &Path) -> io::Result<ClipHashes> {
        let mut played: BTreeMap<String, BTreeSet<(ModelRef, usize)>> = BTreeMap::new();
        for id in content.ids::<BodyDef>() {
            for clip in &ActorModel::get(content, id).rig().clips {
                played
                    .entry(clip.file.path())
                    .or_default()
                    .insert((clip.file.clone(), clip.animation));
            }
        }
        let hashes = played
            .into_par_iter()
            .map(|(file, clips)| {
                let unread = |why: String| io::Error::other(format!("{file}: {why}"));
                let library = ClipLibrary::read(&fs::read(game.join(&file))?).map_err(unread)?;
                let tree = library.tree();
                clips
                    .into_iter()
                    .map(|clip| {
                        let keys = library.keys(clip.1).map_err(unread)?;
                        Ok((clip, hash(&key_bytes(&tree, &keys))))
                    })
                    .collect::<io::Result<Vec<_>>>()
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(ClipHashes(hashes.into_iter().flatten().collect()))
    }
}

/// Every key of a clip, joint by joint in the order of their names.
pub fn key_bytes(tree: &NodeTree, keys: &ClipKeys) -> Vec<u8> {
    fn put<T: Copy, const N: usize>(
        bytes: &mut Vec<u8>,
        keys: &Option<Keys<T>>,
        numbers: impl Fn(T) -> [f32; N],
    ) {
        let Some(keys) = keys else {
            bytes.push(0);
            return;
        };
        bytes.push(if keys.stepped { 1 } else { 2 });
        bytes.extend((keys.times.len() as u64).to_le_bytes());
        let values = keys.values.iter().flat_map(|value| numbers(*value));
        for number in keys.times.iter().copied().chain(values) {
            bytes.extend(number.to_le_bytes());
        }
    }
    let mut tracks: Vec<_> = keys
        .tracks
        .iter()
        .filter_map(|track| Some((tree.nodes.get(track.node)?.name.as_str(), track)))
        .collect();
    tracks.sort_by_key(|(joint, _)| *joint);
    let mut bytes = Vec::new();
    for (joint, track) in tracks {
        bytes.extend((joint.len() as u64).to_le_bytes());
        bytes.extend(joint.as_bytes());
        put(&mut bytes, &track.translation, |at| at.to_array());
        put(&mut bytes, &track.rotation, |turn| turn.to_array());
        put(&mut bytes, &track.scale, |scale| scale.to_array());
    }
    bytes
}

impl ClipOfFile {
    fn of(model: &ActorModel, clip: &ClipName) -> io::Result<ClipOfFile> {
        let rig = model.rig();
        let played = rig.played(clip).ok_or_else(|| {
            io::Error::other(format!("{clip} is played and not a clip of its body"))
        })?;
        Ok(ClipOfFile {
            clip: clip.0.clone(),
            file: rig.clips[played].file.path(),
        })
    }
}

impl Body {
    fn of(
        content: &Content,
        id: BodyId,
        keys: &ClipHashes,
        gestures: &BTreeSet<PlayName>,
    ) -> io::Result<Body> {
        let model = ActorModel::get(content, id);
        let def = model.def();
        let easing = model.easing();
        let base = content.table::<BodyDef>().based_on(id);
        let bare = Appearance::of(id);
        Ok(Body {
            based_on: base.map(|base| base.path(content).to_owned()),
            radius: model.hitbox().radius,
            height: model.hitbox().height,
            scale: model.scale(),
            airborne: model.airborne(),
            joints: joints_of(&model.rig().tree),
            hands: model
                .hands()
                .iter()
                .map(|hand| HandHeld::of(model, hand))
                .collect::<io::Result<_>>()?,
            stances: std::iter::once(None)
                .chain(model.stances().into_iter().map(Some))
                .map(|stance| Stance::of(content, model, stance, gestures))
                .collect::<io::Result<_>>()?,
            clips: clips_of(content, model, keys),
            moves_beyond_clips: model
                .layers()
                .iter()
                .map(|layer| Moving::all_of(content, model, layer))
                .collect::<io::Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
            easing: Easing {
                turn: easing.turn,
                crossfade: easing.crossfade,
                rest: easing.rest,
                shift: easing.shift,
                clasp: easing.clasp,
                curve: json_of(&easing.curve)?,
                loops_start: if model.in_step() {
                    LoopStart::AtStart
                } else {
                    LoopStart::Anywhere
                },
            },
            pieces: pieces_of(&drawn(content, model, &bare)),
            tints: def
                .paints
                .iter()
                .map(|(paint, of)| Tint {
                    name: paint.0.clone(),
                    label: of.label.clone(),
                    color: of.colour.0,
                    metal: of.metal,
                })
                .collect(),
            look: look::offered(def)
                .iter()
                .map(|option| LookOffer::of(content, model, option, &bare))
                .collect(),
            effects: model
                .def()
                .effects
                .iter()
                .map(|play| {
                    Ok(Plays {
                        effect: play.effect.path(content).to_owned(),
                        on: json_of(&play.part)?,
                        fill: play
                            .params
                            .iter()
                            .map(|(name, value)| Ok((name.clone(), json_of(value)?)))
                            .collect::<io::Result<_>>()?,
                    })
                })
                .collect::<io::Result<_>>()?,
        })
    }
}

fn drawn(content: &Content, model: &ActorModel, look: &Appearance) -> Vec<Skin> {
    let look = appearance::look(content, look, &BTreeMap::new());
    model.dressed(&look).skins
}

fn joints_of(rig: &NodeTree) -> Vec<Joint> {
    let mut joints: Vec<Joint> = rig
        .nodes
        .iter()
        .map(|node| Joint {
            name: node.name.clone(),
            parent: node.parent.map(|parent| rig.nodes[parent].name.clone()),
            translation: each(node.rest.translation.to_array()),
            rotation: each(node.rest.rotation.to_array()),
            scale: each(node.rest.scale.to_array()),
        })
        .collect();
    joints.sort_by(|a, b| (&a.name, &a.parent).cmp(&(&b.name, &b.parent)));
    joints
}

fn clips_of(content: &Content, model: &ActorModel, keys: &ClipHashes) -> Vec<PlayedClip> {
    let rig = model.rig();
    let mut clips: Vec<PlayedClip> = rig
        .clips
        .iter()
        .zip(model.marked())
        .map(|(played, (cues, pace))| PlayedClip {
            clip: ClipOfFile {
                clip: played.name.0.clone(),
                file: played.file.path(),
            },
            keys: keys
                .0
                .get(&(played.file.clone(), played.animation))
                .cloned()
                .unwrap_or_default(),
            lasts: played.length,
            moves: played.source.map(|source| {
                let pairs = rig.joint_pairs(source).into_iter();
                pairs.map(|(ours, theirs)| (theirs, ours)).collect()
            }),
            marks: cues
                .iter()
                .map(|cue| Mark {
                    at: cue.at,
                    step: cue.step,
                    lands: cue.apex,
                    sound: cue.sound.map(|sound| sound.path(content).to_owned()),
                })
                .collect(),
            pace: *pace,
        })
        .collect();
    clips.sort_by(|a, b| a.clip.cmp(&b.clip));
    clips
}

fn pieces_of(skins: &[Skin]) -> Vec<Piece> {
    skins
        .iter()
        .map(|skin| Piece {
            mesh: skin.mesh.clone(),
            paint: skin.paint.as_ref().map(|paint| Paint {
                base: paint.base.clone(),
                layers: paint
                    .layers
                    .iter()
                    .map(|layer| PaintLayer {
                        mask: layer.mask.clone(),
                        color: layer.colour.0,
                        metal: layer.metal,
                    })
                    .collect(),
            }),
        })
        .collect()
}

impl HandHeld {
    fn of(model: &ActorModel, hand: &Hand) -> io::Result<HandHeld> {
        let tree = &model.rig().tree;
        let arm = tree.named(hand.joint.as_str());
        let arm = arm.and_then(|joint| tree.nodes[joint].parent);
        let strap = |clip| {
            io::Result::Ok(Strap {
                arm: arm.map(|joint| tree.nodes[joint].name.clone()),
                clip: ClipOfFile::of(model, clip)?,
            })
        };
        let clasp = |clasp: &skeleton::Clasp| {
            io::Result::Ok(Clasp {
                clip: ClipOfFile::of(model, &clasp.clip)?,
                fingers: clasp.fingers.iter().map(|joint| joint.0.clone()).collect(),
            })
        };
        Ok(HandHeld {
            label: hand.name.clone(),
            joint: hand.joint.0.clone(),
            offset: hand.offset.0,
            turn: hand.turn.0,
            mirrored: hand.mirrored,
            strap: hand.strap.as_ref().map(strap).transpose()?,
            clasp: hand.clasp.as_ref().map(clasp).transpose()?,
            chest: hand.chest.as_ref().map(|chest| chest.0.clone()),
        })
    }
}

impl Stance {
    fn of(
        content: &Content,
        model: &ActorModel,
        stance: Option<StanceId>,
        gestures: &BTreeSet<PlayName>,
    ) -> io::Result<Stance> {
        let mut plays = Vec::new();
        for &action in Action::VARIANTS {
            let motion = Motion::Action(action);
            let does = Does::Action(json_of(&action)?);
            plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
        }
        for &pose in Pose::VARIANTS.iter().filter(|pose| **pose != Pose::Idle) {
            if model.holds(stance, pose) {
                let motion = Motion::Action(Action::Idle);
                let does = Does::Pose(json_of(&pose)?);
                plays.push(Cell::of(model, stance, &motion, pose, does)?);
            }
            for (motion, does) in [
                (Motion::Begin(pose), Does::Begin(json_of(&pose)?)),
                (Motion::End(pose), Does::End(json_of(&pose)?)),
            ] {
                if model.plays(stance, &motion) {
                    plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
                }
            }
        }
        let named = model.play_names().into_iter();
        let named = named.filter(|name| !ENGINE_PLAYS.contains(&name.as_str()));
        let (gestures, moves): (Vec<_>, Vec<_>) = named.partition(|name| gestures.contains(*name));
        for name in moves {
            let motion = Motion::Move(MoveName::new(name.0.clone()));
            let does = Does::Move(name.0.clone());
            plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
        }
        for name in gestures {
            let motion = Motion::Gesture(GestureName::new(name.0.clone()));
            if model.plays(stance, &motion) {
                let does = Does::Gesture(name.0.clone());
                plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
            }
        }
        Ok(Stance {
            stance: stance.map(|stance| stance.path(content).to_owned()),
            plays,
            gaits: model
                .gaits(stance)
                .iter()
                .map(|paced| {
                    Ok(Gait {
                        gait: json_of(&paced.gait)?,
                        speed: MetersPerSec(Meters(paced.pace.0.0 * f64::from(model.scale()))),
                    })
                })
                .collect::<io::Result<_>>()?,
        })
    }
}

impl Cell {
    fn of(
        model: &ActorModel,
        stance: Option<StanceId>,
        motion: &Motion,
        pose: Pose,
        does: Does,
    ) -> io::Result<Cell> {
        let cell = model.cell(stance, motion, pose);
        let Times([at_least, at_most]) = cell.times;
        Ok(Cell {
            does,
            clips: (0..cell.clips.len())
                .map(|pick| {
                    let resolved = model.resolve(stance, motion, pose, pick);
                    let lands = resolved.cues.iter().find(|cue| cue.apex);
                    Ok(Picked {
                        clip: ClipOfFile::of(model, resolved.clip)?,
                        part: resolved.only.map(|part| Part::of(model, part)),
                        lasts: resolved.length,
                        lands: lands.map_or(Seconds(0.0), |cue| cue.at.seconds()),
                        pace: resolved.pace,
                    })
                })
                .collect::<io::Result<_>>()?,
            turns: if cell.in_turn {
                Turns::InTurn
            } else {
                Turns::Random
            },
            at_least,
            at_most,
            joins: cell
                .joins
                .iter()
                .map(|join| {
                    Ok(Join {
                        from: ClipOfFile::of(model, &join.from)?,
                        to: ClipOfFile::of(model, &join.to)?,
                        by: ClipOfFile::of(model, &join.clip)?,
                    })
                })
                .collect::<io::Result<_>>()?,
        })
    }
}

impl Part {
    fn of(model: &ActorModel, part: KeptTo) -> Part {
        let rig = model.rig();
        let joints = rig.part(part);
        let nodes = &rig.tree.nodes;
        let begins = |joint: &&usize| {
            let parent = nodes[**joint].parent;
            parent.is_none_or(|parent| !joints.contains(&parent))
        };
        let begin = joints.iter().filter(begins);
        Part {
            joints: begin.map(|&joint| nodes[joint].name.clone()).collect(),
        }
    }
}

impl Moving {
    /// What `layer` moves: one of each, but for an arm carried in several stances, one of each
    /// stance.
    fn all_of(content: &Content, model: &ActorModel, layer: &Layer) -> io::Result<Vec<Moving>> {
        let during: Vec<Value> = (layer.during().iter())
            .map(|action| Ok(json_of(action)?))
            .collect::<io::Result<_>>()?;
        let moved = Movement::all_of(content, model, layer)?.into_iter();
        Ok(moved
            .map(|how| Moving {
                how,
                during: during.clone(),
            })
            .collect())
    }
}

impl Movement {
    fn all_of(content: &Content, model: &ActorModel, layer: &Layer) -> io::Result<Vec<Movement>> {
        let alone = match layer {
            Layer::Carry {
                from,
                clip,
                stances,
                ease,
                during: _,
            } => {
                return (stances.iter())
                    .map(|stance| {
                        Ok(Movement::Carry {
                            from: from.0.clone(),
                            clip: ClipOfFile::of(model, clip)?,
                            stance: stance.path(content).to_owned(),
                            ease: *ease,
                        })
                    })
                    .collect();
            }
            Layer::Feet {
                legs,
                gait,
                stride,
                lift,
                step,
                lead,
                rise,
                pitch,
                roll,
                settle,
                during: _,
            } => Movement::Feet {
                legs: legs
                    .iter()
                    .map(|leg| leg.iter().map(|joint| joint.0.clone()).collect())
                    .collect(),
                gait: json_of(gait)?,
                stride: *stride,
                lift: *lift,
                step: *step,
                lead: *lead,
                most_rise: *rise,
                most_pitch: *pitch,
                most_roll: *roll,
                settle: *settle,
            },
            Layer::Chain {
                from,
                follow,
                stiffness,
                drag,
                gravity,
                during: _,
            } => Movement::Chain {
                from: from.0.clone(),
                follow: *follow,
                stiffness: *stiffness,
                drag: *drag,
                gravity: *gravity,
            },
            Layer::Wave {
                from,
                amplitude,
                hz,
                lag,
                during: _,
            } => Movement::Wave {
                from: from.0.clone(),
                amplitude: amplitude.0,
                hertz: hz.0,
                lag: *lag,
            },
            Layer::Squash {
                joint,
                by_speed,
                on_step,
                ease,
                most,
                during: _,
            } => Movement::Squash {
                joint: joint.0.clone(),
                by_speed: *by_speed,
                on_step: *on_step,
                ease: *ease,
                most: *most,
            },
        };
        Ok(vec![alone])
    }
}

impl LookOffer {
    fn of(
        content: &Content,
        model: &ActorModel,
        option: &LookOption,
        bare: &Appearance,
    ) -> LookOffer {
        let choices = look::choices(content, option, bare);
        let offers = match &option.of {
            LookOptionOf::Body => Offers::Bodies(
                choices
                    .iter()
                    .filter_map(|choice| match choice {
                        LookChoice::Body(body) => Some(body.path(content).to_owned()),
                        _ => None,
                    })
                    .collect(),
            ),
            LookOptionOf::Clothes { .. } => {
                let own = pieces_of(&drawn(content, model, bare));
                Offers::Parts(
                    choices
                        .iter()
                        .map(|choice| {
                            let (worn, _) = look::with_choice(content, option, bare, choice);
                            let drawn = pieces_of(&drawn(content, model, &worn));
                            PartChoice {
                                part: match choice {
                                    LookChoice::Piece(piece) => Some(identity(content, *piece)),
                                    _ => None,
                                },
                                takes_off: own
                                    .iter()
                                    .filter(|piece| !drawn.contains(piece))
                                    .map(|piece| piece.mesh.clone())
                                    .collect(),
                                puts_on: drawn
                                    .into_iter()
                                    .filter(|piece| !own.contains(piece))
                                    .collect(),
                            }
                        })
                        .collect(),
                )
            }
            LookOptionOf::Paint { paint, .. } => Offers::Colors {
                tint: paint.0.clone(),
                swatches: choices
                    .iter()
                    .filter_map(|choice| match choice {
                        LookChoice::Swatch(swatch) => Some(Swatch {
                            label: swatch.label.clone(),
                            color: swatch.colour.0,
                        }),
                        _ => None,
                    })
                    .collect(),
            },
            LookOptionOf::Size(SizeRange { from, to }) => Offers::Sizes {
                least: from.0,
                most: to.0,
            },
        };
        LookOffer {
            key: option.key.0.clone(),
            label: option.label(&messages::of(content).look).to_owned(),
            offers,
        }
    }
}

/// What saves name `piece` by.
fn identity(content: &Content, piece: PieceId) -> String {
    let piece = content.built::<Pieces>().get(piece);
    piece.map_or_else(String::new, |piece| piece.identity.clone())
}

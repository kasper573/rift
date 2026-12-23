//! Every body as it moves and looks: what plays for each thing it does in each stance, what those
//! clips are, and what each choice of its look puts on it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use engine::core::content::Content;
use engine::core::content::gltf::{ClipKeys, ClipLibrary, Keys, NodeTree};
use engine::core::content::serial::json_of;
use engine::core::render::world::body::Skin;
use engine::core::units::{Degrees, Meters, MetersPerSec, Millis, Seconds};
use engine::systems::actor::appearance::{self, Appearance};
use engine::systems::actor::look::{self, LookChoice, LookOption};
use engine::systems::actor::model::{ActorModel, ModelDef, ModelId};
use engine::systems::actor::playing::Motion;
use engine::systems::actor::skeleton::{Clip, Hand, Layer, SkeletonDef};
use engine::systems::actor::stance::StanceId;
use engine::systems::actor::{Action, Pose};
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
    let bodies = content.table::<ModelDef>();
    for (id, _) in bodies.iter() {
        canonical::write(
            &file_in(folder, id.path(content)),
            &Body::of(content, id, &keys)?,
        )?;
    }
    Ok(bodies.len())
}

#[derive(Serialize)]
struct Body {
    build: Option<String>,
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
    name: String,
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
    arm: String,
    clip: ClipName,
}

#[derive(Serialize)]
struct Clasp {
    clip: ClipName,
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
    turns: Value,
    at_least: u32,
    at_most: u32,
    joins: Vec<Join>,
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
    clip: ClipName,
    /// The part of the body it is kept to.
    part: Option<Part>,
    lasts: Seconds,
    lands: Seconds,
    /// The ground it covers at its own speed.
    pace: Option<MetersPerSec>,
}

#[derive(Serialize)]
struct Part {
    name: String,
    joints: Vec<String>,
}

#[derive(Serialize)]
struct Join {
    from: ClipName,
    to: ClipName,
    by: ClipName,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct ClipName {
    clip: String,
    file: String,
}

#[derive(Serialize)]
struct PlayedClip {
    #[serde(flatten)]
    clip: ClipName,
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
        legs: Vec<Leg>,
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
        clip: ClipName,
        stance: String,
        ease: Seconds,
    },
}

#[derive(Serialize)]
struct Leg {
    name: String,
    joints: Vec<String>,
}

#[derive(Serialize)]
struct Easing {
    turn: Seconds,
    crossfade: Seconds,
    rest: Seconds,
    shift: Seconds,
    clasp: Seconds,
    curve: Value,
    loops_start: Value,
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
    channel: usize,
    inverted: bool,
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

/// A hash of the keys of every clip some skeleton plays, by what names it.
struct ClipHashes(HashMap<Clip, String>);

impl ClipHashes {
    /// Reads each glTF file once, however many of its clips play.
    fn read(content: &Content, game: &Path) -> io::Result<ClipHashes> {
        let mut played: BTreeMap<String, BTreeMap<Clip, usize>> = BTreeMap::new();
        for id in content.ids::<ModelDef>() {
            for clip in &ActorModel::get(content, id).skeleton().clips {
                played
                    .entry(clip.clip.file().path())
                    .or_default()
                    .insert(clip.clip.clone(), clip.animation);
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
                    .map(|(clip, animation)| {
                        let keys = library.keys(animation).map_err(unread)?;
                        Ok((clip, hash(&key_bytes(&tree, &keys))))
                    })
                    .collect::<io::Result<Vec<_>>>()
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(ClipHashes(hashes.into_iter().flatten().collect()))
    }
}

/// Every key of a clip, joint by joint in the order of their names.
fn key_bytes(tree: &NodeTree, keys: &ClipKeys) -> Vec<u8> {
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

impl ClipName {
    fn of(clip: &Clip) -> ClipName {
        let file = clip.file().path();
        let name = match clip.take() {
            Some(take) => take.0.clone(),
            None => {
                let name = file.rsplit('/').next().unwrap_or(&file);
                name.rsplit_once('.')
                    .map_or(name, |(stem, _)| stem)
                    .to_owned()
            }
        };
        ClipName { clip: name, file }
    }
}

impl Body {
    fn of(content: &Content, id: ModelId, keys: &ClipHashes) -> io::Result<Body> {
        let model = ActorModel::get(content, id);
        let skeleton = model.skeleton();
        let def = &skeleton.def;
        let bare = Appearance::of(id);
        Ok(Body {
            build: model.build().map(|build| build.0.clone()),
            radius: model.hitbox().radius,
            height: model.hitbox().height,
            scale: model.scale(),
            airborne: model.airborne(),
            joints: joints_of(&skeleton.rig),
            hands: def.hands.iter().map(HandHeld::of).collect(),
            stances: std::iter::once(None)
                .chain(def.stances.iter().map(|set| Some(set.stance)))
                .map(|stance| Stance::of(content, model, stance))
                .collect::<io::Result<_>>()?,
            clips: clips_of(content, model, keys),
            moves_beyond_clips: def
                .layers
                .iter()
                .map(|layer| Moving::of(content, layer))
                .collect::<io::Result<_>>()?,
            easing: Easing {
                turn: def.easing.turn,
                crossfade: def.easing.crossfade,
                rest: def.easing.rest,
                shift: def.easing.shift,
                clasp: def.easing.clasp,
                curve: json_of(&def.easing.curve)?,
                loops_start: json_of(&def.loop_start)?,
            },
            pieces: pieces_of(&model.body().skins),
            tints: def
                .tints
                .iter()
                .map(|tint| Tint {
                    name: tint.name.0.clone(),
                    label: tint.label.clone(),
                    color: tint.colour.0,
                    metal: tint.metal,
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
    let skeleton = model.skeleton();
    let mut clips: Vec<PlayedClip> = skeleton
        .clips
        .iter()
        .map(|played| PlayedClip {
            clip: ClipName::of(&played.clip),
            keys: keys.0.get(&played.clip).cloned().unwrap_or_default(),
            lasts: played.length,
            moves: played.source.map(|source| {
                skeleton.def.sources[source]
                    .pairs
                    .iter()
                    .map(|(theirs, ours)| (theirs.0.clone(), ours.0.clone()))
                    .collect()
            }),
            marks: played
                .cues
                .iter()
                .map(|cue| Mark {
                    at: cue.at,
                    step: cue.step,
                    lands: cue.apex,
                    sound: cue.sound.map(|sound| sound.path(content).to_owned()),
                })
                .collect(),
            pace: played.pace,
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
                        channel: layer.channel,
                        inverted: layer.inverted,
                        color: layer.colour.0,
                        metal: layer.metal,
                    })
                    .collect(),
            }),
        })
        .collect()
}

impl HandHeld {
    fn of(hand: &Hand) -> HandHeld {
        HandHeld {
            name: hand.name.clone(),
            label: hand.label().to_owned(),
            joint: hand.joint.0.clone(),
            offset: hand.offset.0,
            turn: hand.turn.0,
            mirrored: hand.mirrored,
            strap: hand.strap.as_ref().map(|strap| Strap {
                arm: strap.arm.0.clone(),
                clip: ClipName::of(&strap.clip),
            }),
            clasp: hand.clasp.as_ref().map(|clasp| Clasp {
                clip: ClipName::of(&clasp.clip),
                fingers: clasp.fingers.iter().map(|joint| joint.0.clone()).collect(),
            }),
            chest: hand.chest.as_ref().map(|chest| chest.0.clone()),
        }
    }
}

impl Stance {
    fn of(content: &Content, model: &ActorModel, stance: Option<StanceId>) -> io::Result<Stance> {
        let def = &model.skeleton().def;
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
        for name in def.moves().collect::<BTreeSet<_>>() {
            let motion = Motion::Move(name.clone());
            let does = Does::Move(name.0.clone());
            plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
        }
        for name in def.gestures().collect::<BTreeSet<_>>() {
            let motion = Motion::Gesture(name.clone());
            if model.plays(stance, &motion) {
                let does = Does::Gesture(name.0.clone());
                plays.push(Cell::of(model, stance, &motion, Pose::Idle, does)?);
            }
        }
        Ok(Stance {
            stance: stance.map(|stance| stance.path(content).to_owned()),
            plays,
            gaits: model
                .skeleton()
                .gaits(model.build(), stance)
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
        let plays = cell.plays();
        Ok(Cell {
            does,
            clips: (0..cell.clips().len())
                .map(|pick| {
                    let resolved = model.resolve(stance, motion, pose, pick);
                    let lands = resolved.cues.iter().find(|cue| cue.apex);
                    Picked {
                        clip: ClipName::of(resolved.clip),
                        part: resolved
                            .only
                            .map(|group| Part::of(&model.skeleton().def, &group.0)),
                        lasts: resolved.length,
                        lands: lands.map_or(Seconds(0.0), |cue| cue.at.seconds()),
                        pace: resolved.pace,
                    }
                })
                .collect(),
            turns: json_of(&cell.order())?,
            at_least: plays.min,
            at_most: plays.max,
            joins: cell
                .transitions()
                .iter()
                .map(|join| Join {
                    from: ClipName::of(&join.from),
                    to: ClipName::of(&join.to),
                    by: ClipName::of(&join.clip),
                })
                .collect(),
        })
    }
}

impl Part {
    fn of(def: &SkeletonDef, group: &str) -> Part {
        Part {
            name: group.to_owned(),
            joints: def
                .groups
                .iter()
                .filter(|(name, _)| name.0 == group)
                .flat_map(|(_, joints)| joints.iter().map(|joint| joint.0.clone()))
                .collect(),
        }
    }
}

impl Moving {
    fn of(content: &Content, layer: &Layer) -> io::Result<Moving> {
        let how = match layer {
            Layer::Feet {
                legs,
                gait,
                stride,
                lift,
                step,
                lead,
                most_rise,
                most_pitch,
                most_roll,
                settle,
                during: _,
            } => Movement::Feet {
                legs: legs
                    .iter()
                    .map(|leg| Leg {
                        name: leg.name.clone(),
                        joints: leg.joints.iter().map(|joint| joint.0.clone()).collect(),
                    })
                    .collect(),
                gait: json_of(gait)?,
                stride: *stride,
                lift: *lift,
                step: *step,
                lead: *lead,
                most_rise: *most_rise,
                most_pitch: *most_pitch,
                most_roll: *most_roll,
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
            Layer::Carry {
                from,
                clip,
                stance,
                ease,
                during: _,
            } => Movement::Carry {
                from: from.0.clone(),
                clip: ClipName::of(clip),
                stance: stance.path(content).to_owned(),
                ease: *ease,
            },
        };
        Ok(Moving {
            how,
            during: layer
                .during()
                .iter()
                .map(|action| Ok(json_of(action)?))
                .collect::<io::Result<_>>()?,
        })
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
        let offers = match option {
            LookOption::Model { .. } => Offers::Bodies(
                choices
                    .iter()
                    .filter_map(|choice| match choice {
                        LookChoice::Model(body) => Some(body.path(content).to_owned()),
                        _ => None,
                    })
                    .collect(),
            ),
            LookOption::Parts { .. } => {
                let own = pieces_of(&model.body().skins);
                Offers::Parts(
                    choices
                        .iter()
                        .map(|choice| {
                            let (worn, _) = look::with_choice(content, option, bare, choice);
                            let look = appearance::look(content, &worn, &BTreeMap::new());
                            let drawn = pieces_of(&model.dressed(content, &look).skins);
                            PartChoice {
                                part: match choice {
                                    LookChoice::Part(part) => Some(part.path(content).to_owned()),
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
            LookOption::Tint { tint, .. } => Offers::Colors {
                tint: tint.0.clone(),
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
            LookOption::Size { least, most, .. } => Offers::Sizes {
                least: least.0,
                most: most.0,
            },
        };
        LookOffer {
            key: option.key().0.clone(),
            label: option.label().to_owned(),
            offers,
        }
    }
}

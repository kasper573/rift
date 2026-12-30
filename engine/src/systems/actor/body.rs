//! A body as its file holds it: how a creature, a person, a boat or a turret looks, moves, is hit,
//! holds things, is dressed and is ridden. One based on another says only what differs, over what
//! that one says once the words it swaps are replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::Action;
use super::appearance::BodySize;
use super::rigging;
use super::skeleton::{
    BodyEasing, BodyRegion, ClipName, EquipmentSlot, JointName, LocalOffset, LocalTurn,
    LookOptionKey, MAX_CUES, MAX_HANDS, NameKind, PieceGroupKey, PieceKey, PlayName, Swatch, Times,
    TintName,
};
use super::stance::StanceId;
use crate::core::audio::playback::SfxId;
use crate::core::content::{AssetKind, GameText};
use crate::core::content::{
    Bundle, ContentFile, ContentId, ContentProblem, DATA_PART, ErrorPlace, FileShape, FileSize,
    FileWriter, ImageRef, ModelRef, PartSpec, Parts, RowCheck, SchemaMark, laid_as_group,
    laid_as_value, serial,
};
use crate::core::geometry::Capsule;
use crate::core::math::Rgb;
use crate::core::render::world::layers::Gait;
use crate::core::script::{BehavingRow, Behaviour, RunnerKind};
use crate::core::units::{Hertz, Meters, MetersPerSec, Millis, Radians, Seconds};
use crate::core::vfx::VfxPlay;
use crate::systems::area::prop::MAX_EFFECTS;
use crate::systems::mount::{MOUNT_RUNNER, Ridden};

pub type BodyId = ContentId<BodyDef>;

/// How something keeps in the air over the land or the liquid below it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct Hover {
    /// How high its feet are.
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub height: Meters,
    /// How slowly that height follows what lies below, and it sinks as it dies.
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub eases: Seconds,
}

impl Hover {
    /// How high it is a frame of `delta` on from where it was at `from`, over `below`.
    pub fn risen(self, from: Meters, below: Meters, delta: Seconds) -> Meters {
        let at = self.toward(from, below + self.height, delta);
        Meters(at.0.max(below.0))
    }

    /// How high it is a frame on from `from` as it comes down to `below`.
    pub fn sunk(self, from: Meters, below: Meters, delta: Seconds) -> Meters {
        self.toward(from, below, delta)
    }

    fn toward(self, from: Meters, to: Meters, delta: Seconds) -> Meters {
        let closed = if self.eases.0 > 0.0 {
            1.0 - (-3.0 * delta.0 / self.eases.0).exp()
        } else {
            1.0
        };
        Meters(from.0 + (to.0 - from.0) * f64::from(closed))
    }

    pub(crate) fn check(self, at: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{at}/height"), self.height.0, 0.0, "m");
        cx.at_least(format!("{at}/eases"), self.eases.0, 0.0, "s");
    }
}

/// How a creature, a person or a thing that is ridden looks, moves, is hit, holds things and is
/// dressed.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyDef {
    #[serde(skip)]
    pub model: BodyModel,
    /// The words replaced in the names of the clips and the pieces this body takes from the one it
    /// is based on, such as one name for hers.
    #[schemars(title = "Names swapped")]
    #[schemars(transform = SchemaMark::OfBase.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("the same names"))]
    #[schemars(transform = laid_as_value)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub swap: BTreeMap<String, String>,
    /// How large the model stands, 1 being as it was made.
    #[schemars(extend("default" = BodySize::default()))]
    #[serde(default, skip_serializing_if = "BodySize::is_own")]
    pub size: BodySize,
    /// Whether it walks over ground that is blocked for others.
    #[schemars(title = "Flies")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub flies: bool,
    /// How it keeps off what lies under it; on its feet without.
    #[schemars(transform = SchemaMark::Blank.with("on its feet"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hovers: Option<Hover>,
    /// Whether bodies that begin a motion together move together, rather than each at a point of
    /// its own.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "Moves in step")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub in_step: bool,
    /// Effects that play over and over on whoever has the body, such as the embers of a thing of
    /// fire.
    #[schemars(title = "Always shows")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<VfxPlay>,
    /// Files of clips made on another set of joints, such as a seller's.
    #[schemars(title = "Rig")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retarget: Vec<BorrowedClips>,
    /// The upright space the body is hit in.
    pub hitbox: BodyHitbox,
    /// What the body plays for each thing it does.
    pub plays: Plays,
    /// What it plays differently while it holds something, by how it holds it.
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = laid_as_group)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stances: BTreeMap<StanceId, Plays>,
    /// Arms held still while the body holds something, over whatever else it plays.
    #[schemars(title = "Arms held still")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carries: Vec<CarriedArm>,
    /// The moments that matter on each clip, wherever it plays.
    #[schemars(transform = laid_as_group)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<ClipName, ClipMarks>,
    /// The places something held hangs: the first is the main hand, the second the off hand.
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hands: Vec<BodyHand>,
    /// The joint that what is held steady is kept off, such as a lantern.
    #[schemars(transform = SchemaMark::Blank.with("its hands hold nothing steady"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chest: Option<JointName>,
    /// Feet that stay where they touched the ground until they step on.
    #[schemars(title = "Planted feet")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feet: Option<PlantedFeet>,
    /// Parts that trail behind the body, such as a tail or a cape.
    #[schemars(title = "Springy parts")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub springs: Vec<SpringyParts>,
    /// Parts a wave travels down, such as tentacles or a sail.
    #[schemars(title = "Swaying parts")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sways: Vec<SwayingParts>,
    /// A joint that is squashed by speed and on each step.
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squash: Option<SquashedJoint>,
    /// How the body goes from one way of standing to the next.
    pub eases: BodyEasing,
    /// The pieces the body has on of itself, under everything else.
    #[schemars(title = "Has on of itself")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wears: Vec<PieceKey>,
    /// Where items are worn besides the hands, in the words a player reads and in the order they
    /// are laid on.
    #[schemars(transform = SchemaMark::Words.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<EquipmentSlot>,
    /// The picture all its pieces are drawn with.
    #[schemars(transform = SchemaMark::Blank.with("the model's own materials"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<ImageRef>,
    /// What a portrait shows of the body.
    #[schemars(title = "Portrait shows")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("whatever players choose the pieces of"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<Vec<BodyRegion>>,
    /// The colours the body is painted in, in the order they are laid.
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = laid_as_group)]
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub paints: IndexMap<TintName, BodyPaint>,
    /// What there is to lay over the body: hair, beards, clothes and the like.
    #[schemars(title = "Pieces")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = laid_as_group)]
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub wardrobe: IndexMap<PieceGroupKey, WardrobeGroup>,
    /// What players may choose of their look, in the order they are asked.
    #[schemars(title = "Players may choose")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub players_choose: Vec<ChosenByPlayers>,
    /// Makes it something players can ride.
    #[schemars(title = "Can be ridden")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ridden: Option<Ridden>,
}

/// The model beside a body's file, and that of the body it is based on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyModel {
    pub own: Option<ModelRef>,
    pub base: Option<ModelRef>,
}

impl BodyModel {
    /// The model that holds the body's joints and clips: its base's, where it has one.
    pub fn rig(&self) -> Option<&ModelRef> {
        self.base.as_ref().or(self.own.as_ref())
    }

    /// The model it is drawn as.
    pub fn drawn(&self) -> Option<&ModelRef> {
        self.own.as_ref().or(self.base.as_ref())
    }
}

/// The upright space a body is hit in.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct BodyHitbox {
    /// How far it reaches from the middle.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub radius: Meters,
    /// How tall it is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub height: Meters,
}

impl From<BodyHitbox> for Capsule {
    fn from(BodyHitbox { radius, height }: BodyHitbox) -> Capsule {
        Capsule { radius, height }
    }
}

/// Clips made on another set of joints than the body's own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct BorrowedClips {
    /// The files that hold the clips.
    #[schemars(title = "Clip files made on another rig")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub clips: Vec<ModelRef>,
    /// Which joint of this body each of their joints moves.
    #[schemars(title = "Joints of the other rig, and of this body")]
    pub joints: BTreeMap<JointName, JointName>,
}

/// What a body plays, by what it plays it for.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(transparent)]
pub struct Plays(pub BTreeMap<PlayName, Play>);

/// A clip, or several that take turns.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Play {
    #[schemars(title = "One clip")]
    Clip(ClipName),
    #[schemars(title = "Several clips, or more to say of one")]
    Turns(Box<ClipTurns>),
}

/// How clips take turns, and what of the body they move.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct ClipTurns {
    /// The clips: one is drawn each time, never the same twice running where there are others.
    pub clips: Vec<ClipName>,
    /// Whether they play in the order listed instead.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub in_turn: bool,
    /// How often one clip repeats on its turn, at least and at most.
    #[schemars(extend("default" = Times::default()))]
    #[serde(default, skip_serializing_if = "Times::is_once")]
    pub times: Times,
    /// The joints it moves, with all under them, while the rest of the body goes on with what it
    /// did.
    #[schemars(title = "Kept to")]
    #[schemars(transform = SchemaMark::Blank.with("the whole body"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<OneOrMore<JointName>>,
    /// The joints a clip is kept to that differs from the others. None of them is the whole body.
    #[schemars(title = "Kept to, clip by clip")]
    #[schemars(transform = laid_as_value)]
    #[schemars(transform = SchemaMark::Blank.with("every clip as the others"))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub clips_only: BTreeMap<ClipName, Vec<JointName>>,
    /// Played once on the way in, any one of them.
    #[schemars(title = "Going in")]
    #[schemars(transform = SchemaMark::Blank.with("eases straight in"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begins: Option<OneOrMore<ClipName>>,
    /// Played once on the way out, any one of them.
    #[schemars(title = "Coming out")]
    #[schemars(transform = SchemaMark::Blank.with("eases straight out"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<OneOrMore<ClipName>>,
    /// Clips that join one of them to another.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<Join>,
}

/// One of something, or a list of them.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OneOrMore<T> {
    #[schemars(title = "One")]
    One(T),
    #[schemars(title = "Several")]
    More(Vec<T>),
}

impl<T> OneOrMore<T> {
    pub fn all(&self) -> &[T] {
        match self {
            OneOrMore::One(one) => std::slice::from_ref(one),
            OneOrMore::More(more) => more,
        }
    }
}

/// A clip that plays between two others.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct Join {
    /// The clip before it.
    pub from: ClipName,
    /// The clip after it.
    pub to: ClipName,
    /// The clip that joins the two.
    pub clip: ClipName,
}

impl Play {
    /// The clips that take turns.
    pub fn clips(&self) -> &[ClipName] {
        match self {
            Play::Clip(clip) => std::slice::from_ref(clip),
            Play::Turns(turns) => &turns.clips,
        }
    }

    pub fn turns(&self) -> Option<&ClipTurns> {
        match self {
            Play::Clip(_) => None,
            Play::Turns(turns) => Some(turns),
        }
    }

    /// Every clip it names, with where in it.
    pub fn named(&self) -> Vec<(String, &ClipName)> {
        let Play::Turns(turns) = self else {
            return self
                .clips()
                .iter()
                .map(|clip| (String::new(), clip))
                .collect();
        };
        let listed = |field: &'static str, clips: &'_ [ClipName]| -> Vec<(String, usize)> {
            (0..clips.len())
                .map(|at| (format!("/{field}/{at}"), at))
                .collect()
        };
        let mut named: Vec<(String, &ClipName)> = listed("clips", &turns.clips)
            .into_iter()
            .map(|(at, index)| (at, &turns.clips[index]))
            .collect();
        for (field, way) in [("begins", &turns.begins), ("ends", &turns.ends)] {
            match way {
                Some(OneOrMore::One(clip)) => named.push((format!("/{field}"), clip)),
                Some(OneOrMore::More(clips)) => named.extend(
                    listed(field, clips)
                        .into_iter()
                        .map(|(at, index)| (at, &clips[index])),
                ),
                None => {}
            }
        }
        for (index, join) in turns.joins.iter().enumerate() {
            named.push((format!("/joins/{index}/clip"), &join.clip));
        }
        named
    }

    fn renamed(&mut self, name: &impl Fn(&ClipName) -> ClipName) {
        match self {
            Play::Clip(clip) => *clip = name(clip),
            Play::Turns(turns) => {
                let ways = turns.begins.iter_mut().chain(&mut turns.ends);
                for way in ways {
                    match way {
                        OneOrMore::One(clip) => *clip = name(clip),
                        OneOrMore::More(clips) => {
                            clips.iter_mut().for_each(|clip| *clip = name(clip))
                        }
                    }
                }
                turns.clips.iter_mut().for_each(|clip| *clip = name(clip));
                for join in &mut turns.joins {
                    for clip in [&mut join.from, &mut join.to, &mut join.clip] {
                        *clip = name(clip);
                    }
                }
                turns.clips_only = std::mem::take(&mut turns.clips_only)
                    .into_iter()
                    .map(|(clip, joints)| (name(&clip), joints))
                    .collect();
            }
        }
    }
}

/// An arm held still while the body holds something.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct CarriedArm {
    /// What it holds, by how it holds it.
    pub r#in: StanceId,
    /// The joint the arm begins at.
    pub from: JointName,
    /// The clip whose first moment is the pose it is held in.
    pub r#as: ClipName,
    /// What the body must be doing for the arm to be held.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("standing, walking, running and talking"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
}

/// What a body is doing.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "Action", into = "Action")]
#[schemars(!try_from, !into)]
pub enum Doing {
    /// Standing.
    Idle,
    /// Walking.
    Walk,
    /// Running.
    Run,
    /// Talking.
    Talk,
    /// Being hurt.
    Hurt,
}

impl Doing {
    /// What a body is doing where nothing says when something of it runs.
    pub const CALM: [Doing; 4] = [Doing::Idle, Doing::Walk, Doing::Run, Doing::Talk];
}

impl TryFrom<Action> for Doing {
    type Error = &'static str;

    fn try_from(action: Action) -> Result<Doing, &'static str> {
        match action {
            Action::Idle => Ok(Doing::Idle),
            Action::Walk => Ok(Doing::Walk),
            Action::Run => Ok(Doing::Run),
            Action::Talk => Ok(Doing::Talk),
            Action::Hurt => Ok(Doing::Hurt),
            Action::Attack | Action::Dead => {
                Err("an attack and a death always play their clip alone")
            }
        }
    }
}

impl From<Doing> for Action {
    fn from(doing: Doing) -> Action {
        match doing {
            Doing::Idle => Action::Idle,
            Doing::Walk => Action::Walk,
            Doing::Run => Action::Run,
            Doing::Talk => Action::Talk,
            Doing::Hurt => Action::Hurt,
        }
    }
}

/// The moments that matter on a clip.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct ClipMarks {
    /// When the blow lands.
    #[schemars(transform = SchemaMark::Blank.with("at the start"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit: Option<Millis>,
    /// When a foot touches the ground.
    #[schemars(transform = SchemaMark::Blank.with("no footfalls"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Millis>,
    /// How fast the clip carries a body of size 1 over the ground.
    #[schemars(transform = SchemaMark::Blank.with("plays at its own speed"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace: Option<MetersPerSec>,
    /// Sounds heard as the clip plays.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<ClipSound>,
}

impl ClipMarks {
    /// How many moments are marked.
    pub fn count(&self) -> usize {
        usize::from(self.hit.is_some()) + self.steps.len() + self.sounds.len()
    }

    /// When the sound at `index` is heard: at its own moment, at the hit, or as the clip starts.
    pub fn heard_at(&self, sound: &ClipSound) -> Millis {
        sound.at.or(self.hit).unwrap_or(Millis(0.0))
    }
}

/// A sound heard as a clip plays.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct ClipSound {
    /// The sound.
    pub sound: SfxId,
    /// When it is heard.
    #[schemars(transform = SchemaMark::Blank.with("at the hit, or the start without one"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Millis>,
}

/// A place on a body, such as a hand or a seat.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct Point {
    /// The joint it moves with.
    pub joint: JointName,
    /// How far it is from the joint, along the joint's own axes.
    #[schemars(transform = SchemaMark::Blank.with("on the joint"))]
    #[schemars(extend("default" = LocalOffset::default()))]
    #[serde(default, skip_serializing_if = "LocalOffset::is_zero")]
    pub offset: LocalOffset,
    /// How it is turned from the joint, about each of its axes.
    #[schemars(transform = SchemaMark::Blank.with("as the joint"))]
    #[schemars(extend("default" = LocalTurn::default()))]
    #[serde(default, skip_serializing_if = "LocalTurn::is_zero")]
    pub turn: LocalTurn,
}

impl Point {
    pub fn on(joint: impl Into<String>) -> Point {
        Point {
            joint: JointName::new(joint),
            offset: LocalOffset::default(),
            turn: LocalTurn::default(),
        }
    }
}

/// A place something held hangs.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct BodyHand {
    /// What the hand is called.
    pub name: GameText,
    /// Where the handle of what it holds sits.
    #[schemars(title = "Where it holds")]
    pub at: Point,
    /// Whether it is the mirror image of the first hand, as a left hand is of a right.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub mirrored: bool,
    /// How the arm is held under a shield.
    #[schemars(title = "Strapped arm")]
    #[schemars(transform = SchemaMark::Blank.with("a strapped thing hangs from the hand itself"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strap: Option<StrappedArm>,
    /// How the fingers close on what it holds.
    #[schemars(title = "Closed fingers")]
    #[schemars(transform = SchemaMark::Blank.with("the fingers follow the clip"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clasp: Option<ClosedFingers>,
}

/// How an arm is held under what is strapped to it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct StrappedArm {
    /// The clip whose first moment is the pose.
    pub r#as: ClipName,
}

/// How fingers close.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct ClosedFingers {
    /// The first joint of each finger.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub fingers: Vec<JointName>,
    /// The clip whose first moment is the closed fist.
    pub r#as: ClipName,
}

/// Feet that stay where they touched the ground, and how they step on.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct PlantedFeet {
    /// Each leg, from the hip down to the foot.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub legs: Vec<Vec<JointName>>,
    /// How far a foot drifts from its spot before it steps.
    pub stride: Meters,
    /// How high a stepping foot is lifted.
    pub lift: Meters,
    /// How long a foot is in the air.
    pub step: Seconds,
    /// How quickly the body settles onto its feet.
    #[schemars(title = "Settles in")]
    pub settle: Seconds,
    /// How far the feet may raise or lower the body.
    #[schemars(title = "Raises the body")]
    pub rise: Meters,
    /// How far the body leans nose up or down with a slope.
    #[schemars(title = "Leans up and down")]
    pub pitch: f32,
    /// How far the body leans to its side with a slope.
    #[schemars(title = "Leans sideways")]
    pub roll: f32,
    /// How many strides past its spot a stepping foot lands.
    #[schemars(title = "Lands ahead")]
    pub lead: f32,
    /// Which feet step together.
    #[schemars(title = "Steps")]
    #[schemars(transform = SchemaMark::Blank.with("two sets that take turns"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gait: Option<FeetGait>,
    /// What the body must be doing for its feet to be planted.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("standing, walking, running and talking"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
    /// Other legs, with steps of their own.
    #[schemars(title = "Legs with steps of their own")]
    #[schemars(transform = SchemaMark::Blank.with("all its legs step alike"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<MoreLegs>,
}

/// Which feet step together.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeetGait {
    /// One side, then the other.
    Sides,
    /// One leg after the next, down the body.
    OneByOne,
}

impl FeetGait {
    pub fn of(gait: Option<FeetGait>) -> Gait {
        match gait {
            None => Gait::TakingTurns,
            Some(FeetGait::Sides) => Gait::Sides,
            Some(FeetGait::OneByOne) => Gait::OneByOne,
        }
    }
}

/// Legs that step otherwise than the others.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct MoreLegs {
    /// Each leg, from the hip down to the foot.
    pub legs: Vec<Vec<JointName>>,
    /// How far a foot drifts from its spot before it steps.
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stride: Option<Meters>,
    /// How high a stepping foot is lifted.
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift: Option<Meters>,
    /// How long a foot is in the air.
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Seconds>,
    /// How quickly the body settles onto these feet.
    #[schemars(title = "Settles in")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<Seconds>,
    /// How far these feet may raise or lower the body.
    #[schemars(title = "Raises the body")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise: Option<Meters>,
    /// How far these feet lean the body nose up or down.
    #[schemars(title = "Leans up and down")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    /// How far these feet lean the body to its side.
    #[schemars(title = "Leans sideways")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roll: Option<f32>,
    /// How many strides past its spot a stepping foot lands.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "Lands ahead")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<f32>,
    /// Which of these feet step together.
    #[schemars(title = "Steps")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gait: Option<FeetGait>,
    /// What the body must be doing for these feet to be planted.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("as the others"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
}

/// Parts that trail behind the body.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct SpringyParts {
    /// The joints they begin at, each with all under it.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub from: Vec<JointName>,
    /// Whether each joint trails the one before along the path the body went, as a snake does.
    #[schemars(title = "Follows the path")]
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub follow: bool,
    /// How strongly they return.
    #[schemars(extend("default" = SpringyParts::STIFFNESS))]
    #[serde(
        default = "SpringyParts::stiffness",
        skip_serializing_if = "SpringyParts::is_as_stiff"
    )]
    pub stiffness: f32,
    /// How much of a swing they lose, from 0 to 1.
    #[schemars(extend("default" = SpringyParts::DRAG))]
    #[serde(
        default = "SpringyParts::drag",
        skip_serializing_if = "SpringyParts::drags_alike"
    )]
    pub drag: f32,
    /// How strongly they hang.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub gravity: f32,
    /// What the body must be doing for them to spring.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("standing, walking, running and talking"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
}

impl SpringyParts {
    const STIFFNESS: f32 = 0.5;
    const DRAG: f32 = 0.4;

    fn stiffness() -> f32 {
        SpringyParts::STIFFNESS
    }

    fn is_as_stiff(stiffness: &f32) -> bool {
        *stiffness == SpringyParts::STIFFNESS
    }

    fn drag() -> f32 {
        SpringyParts::DRAG
    }

    fn drags_alike(drag: &f32) -> bool {
        *drag == SpringyParts::DRAG
    }
}

/// Parts a wave travels down.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct SwayingParts {
    /// The joints they begin at, each with all under it.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub from: Vec<JointName>,
    /// How far they swing.
    #[schemars(title = "How far")]
    pub amplitude: Radians,
    /// How often they swing.
    #[schemars(title = "How often")]
    pub hz: Hertz,
    /// How far each joint is behind the one before, as a share of a swing.
    pub lag: f32,
    /// What the body must be doing for them to sway.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("standing, walking, running and talking"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
}

/// A joint squashed by speed and on each step, its volume kept.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct SquashedJoint {
    /// The joint that is squashed.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub joint: JointName,
    /// How much it squashes for each metre a second the body travels.
    pub by_speed: f32,
    /// How much it squashes as a foot comes down.
    #[schemars(title = "On each step")]
    pub on_step: f32,
    /// How quickly it squashes and recovers.
    #[schemars(title = "Eases in")]
    pub ease: Seconds,
    /// The most it is squashed, as a share of its height.
    #[schemars(title = "At most")]
    pub most: f32,
    /// What the body must be doing for it to be squashed.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("standing, walking, running and talking"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
    /// Other joints that are squashed.
    #[schemars(title = "Joints squashed besides")]
    #[schemars(transform = SchemaMark::Blank.with("one joint is squashed"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<MoreSquash>,
}

/// Another joint that is squashed.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct MoreSquash {
    /// The joint that is squashed.
    pub joint: JointName,
    /// How much it squashes for each metre a second the body travels.
    #[schemars(transform = SchemaMark::Blank.with("as the first"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_speed: Option<f32>,
    /// How much it squashes as a foot comes down.
    #[schemars(title = "On each step")]
    #[schemars(transform = SchemaMark::Blank.with("as the first"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_step: Option<f32>,
    /// How quickly it squashes and recovers.
    #[schemars(title = "Eases in")]
    #[schemars(transform = SchemaMark::Blank.with("as the first"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<Seconds>,
    /// The most it is squashed, as a share of its height.
    #[schemars(title = "At most")]
    #[schemars(transform = SchemaMark::Blank.with("as the first"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most: Option<f32>,
    /// What the body must be doing for it to be squashed.
    #[schemars(title = "While")]
    #[schemars(transform = SchemaMark::Blank.with("as the first"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub during: Option<Vec<Doing>>,
}

/// A colour a body is painted in, and where.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct BodyPaint {
    /// What players call it.
    #[schemars(transform = SchemaMark::Blank.with("players never read it"))]
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "GameText::is_empty")]
    pub label: GameText,
    /// The colour where nothing else says one.
    pub colour: Rgb,
    /// Whether it shines as metal.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub metal: bool,
    /// A grey picture, white where the body's pieces are painted in it.
    #[schemars(transform = SchemaMark::Blank.with("only pieces that say where"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<ImageRef>,
    /// The colours players may choose between.
    #[schemars(transform = SchemaMark::Blank.with("players can't choose it"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub swatches: Vec<Swatch>,
}

/// Pieces that go on the same part of a body.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct WardrobeGroup {
    /// What players call it.
    #[schemars(transform = SchemaMark::Blank.with("players never read it"))]
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "GameText::is_empty")]
    pub label: GameText,
    /// The parts of the body one of them goes on, in place of whatever was there.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub covers: Vec<BodyRegion>,
    /// The parts of the body one of them takes out of sight, as a hood does the hair.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("hides nothing more"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hides: Vec<BodyRegion>,
    /// The pieces to choose from.
    #[schemars(transform = laid_as_group)]
    pub pieces: IndexMap<PieceKey, WardrobePiece>,
}

/// One of a body's pieces: hair, a beard, a shirt, whatever is laid over its own model.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct WardrobePiece {
    /// What saves name the piece by once its name changed.
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The models it is made of.
    pub files: Vec<ModelRef>,
    /// Whether only this body wears it, and none that takes its pieces under other names.
    #[schemars(title = "Only for this body")]
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub only_here: bool,
    /// The parts of the body it goes on, in place of whatever was there.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("as the rest of its group"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers: Option<Vec<BodyRegion>>,
    /// The parts of the body it takes out of sight.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("as the rest of its group"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hides: Option<Vec<BodyRegion>>,
    /// The picture it is drawn with.
    #[schemars(title = "Painted with")]
    #[schemars(transform = SchemaMark::Blank.with("the body's, painted in its colours"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<PieceTexture>,
    /// Where each colour of the body is painted on a picture of its own.
    #[schemars(transform = laid_as_value)]
    #[schemars(transform = keyed_by_tint)]
    #[schemars(transform = SchemaMark::Blank.with("painted nowhere"))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub masks: BTreeMap<TintName, ImageRef>,
}

fn keyed_by_tint(schema: &mut schemars::Schema) {
    let mut names = schemars::Schema::default();
    names.insert("type".to_owned(), "string".into());
    NameKind::Tint.set_on(&mut names);
    schema.insert("propertyNames".to_owned(), names.into());
}

/// What a piece is drawn with in place of the body's picture.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PieceTexture {
    #[schemars(title = "Its own material")]
    Own(OwnTexture),
    #[schemars(title = "A picture")]
    Picture(ImageRef),
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnTexture {
    /// The material in its model, unpainted.
    Own,
}

/// One thing players choose of their look.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChosenByPlayers {
    /// Which body: this one, or any based on it.
    Body,
    /// How large it stands.
    #[schemars(title = "How large")]
    Size(SizeRange),
    /// Which piece of a group it wears, or none.
    #[schemars(title = "Pieces")]
    Pieces(PieceGroupKey),
    /// Which of a paint's colours it is painted in.
    #[schemars(title = "A colour")]
    Paint(TintName),
}

/// The sizes a body may stand at.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct SizeRange {
    /// The smallest size offered.
    pub from: BodySize,
    /// The largest size offered.
    pub to: BodySize,
}

impl ChosenByPlayers {
    /// What the choice is known by.
    pub fn key(&self) -> LookOptionKey {
        match self {
            ChosenByPlayers::Body => LookOptionKey::new(LookOptionKey::BODY),
            ChosenByPlayers::Size(_) => LookOptionKey::new(LookOptionKey::SIZE),
            ChosenByPlayers::Pieces(group) => LookOptionKey::new(group.0.clone()),
            ChosenByPlayers::Paint(paint) => LookOptionKey::new(paint.0.clone()),
        }
    }
}

/// The names the engine asks a body for, which no move and no gesture may take.
pub const ENGINE_PLAYS: [&str; 10] = [IDLE, WALK, RUN, ATTACK, DEATH, TALK, HURT, SIT, REST, SLEEP];
pub const IDLE: &str = "idle";
pub const WALK: &str = "walk";
pub const RUN: &str = "run";
pub const ATTACK: &str = "attack";
pub const DEATH: &str = "death";
pub const TALK: &str = "talk";
pub const HURT: &str = "hurt";
pub const SIT: &str = "sit";
pub const REST: &str = "rest";
pub const SLEEP: &str = "sleep";

/// The names held until the body does something else.
pub const RESTING_PLAYS: [&str; 3] = [SIT, REST, SLEEP];

/// Whether what a body plays under `name` goes on for as long as the body does the same.
pub fn is_kept_up(name: &str) -> bool {
    [IDLE, WALK, RUN, TALK].contains(&name) || RESTING_PLAYS.contains(&name)
}

/// The radii a hitbox may take.
pub const HITBOX_RADII: RangeInclusive<f64> = 0.1..=4.0;
/// The heights a hitbox may take.
pub const HITBOX_HEIGHTS: RangeInclusive<f64> = 0.2..=8.0;

// A piece is downloaded by every client that sees a body wearing it.
pub const MAX_PIECE_BYTES: FileSize = FileSize::kib(4 * 1024);
/// How many pieces a body may wear at once.
pub const MAX_PIECES: usize = 64;

/// The model a body is, the file its path names.
pub const BODY_GLB: PartSpec = PartSpec::File {
    name: "",
    exts: AssetKind::Model.extensions(),
};

impl ContentFile for BodyDef {
    const TABLE: &'static str = "body";
    const SHAPE: FileShape = FileShape::Media(AssetKind::Model);
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        check_shape(self, cx);
        check_plays(self, cx);
        check_marks(self, cx);
        check_hands(self, cx);
        check_moving(self, cx);
        check_dress(self, cx);
        if let Some(ridden) = &self.ridden {
            ridden.check("/ridden", cx);
        }
        if let Some(hover) = &self.hovers {
            hover.check("/hovers", cx);
        }
    }

    fn lent(base: &Map<String, Value>, own: &Map<String, Value>) -> Option<Map<String, Value>> {
        let own = Swapping::deserialize(Value::Object(own.clone())).ok()?;
        let mut lent = Lent::deserialize(Value::Object(base.clone())).ok()?;
        lent.swap(&Swapped::of(&own.swap));
        match serde_json::to_value(lent).ok()? {
            Value::Object(lent) => Some(lent),
            _ => None,
        }
    }
}

impl Bundle for BodyDef {
    const PARTS: &'static [PartSpec] = &[BODY_GLB];

    fn read_parts(&mut self, parts: &mut Parts) {
        let own = parts
            .file(BODY_GLB)
            .map(|glb| ModelRef::new(parts.path(glb)));
        let base = parts.of_base();
        let based = base.is_some();
        let base = base.and_then(|base| Some(ModelRef::new(base.path(base.file(BODY_GLB)?))));
        if own.is_none() && !based {
            let file = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
            let (data, body) = (file(&parts.path(DATA_PART)), file(parts.bundle()));
            parts.error(
                DATA_PART,
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "missing file",
                    format!("{data} has no {body}.glb beside it"),
                    "a model, or a body to be based on",
                )
                .gap(),
            );
        }
        if !based && !self.swap.is_empty() {
            parts.json_error(
                DATA_PART,
                "/swap",
                ContentProblem::new(
                    "nothing to swap in",
                    "words swapped in what it is not based on",
                    "a body to be based on, since only one based on another swaps words",
                ),
            );
        }
        self.model = BodyModel { own, base };
    }

    fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
        Ok(())
    }
}

impl BehavingRow for BodyDef {
    const OWNER: RunnerKind = MOUNT_RUNNER;

    fn behaviour(&self) -> Behaviour {
        self.ridden
            .as_ref()
            .map(Ridden::behaviour)
            .unwrap_or_default()
    }
}

impl BodyDef {
    /// The colour of each of its paints, where nothing laid over it says otherwise.
    pub fn paint_colours(&self) -> super::skeleton::Colours {
        super::skeleton::Colours(
            self.paints
                .iter()
                .map(|(paint, of)| (paint.clone(), of.colour))
                .collect(),
        )
    }

    /// Every piece there is for it, with the group it is in.
    pub fn pieces(&self) -> impl Iterator<Item = (&PieceGroupKey, &PieceKey, &WardrobePiece)> {
        self.wardrobe.iter().flat_map(|(group, of)| {
            of.pieces
                .iter()
                .map(move |(key, piece)| (group, key, piece))
        })
    }

    /// The regions a portrait of it shows: those it says, or those of the pieces players choose.
    pub fn shown_in_portrait(&self) -> Vec<BodyRegion> {
        self.portrait.clone().unwrap_or_else(|| {
            let mut regions = Vec::new();
            for chosen in &self.players_choose {
                let ChosenByPlayers::Pieces(group) = chosen else {
                    continue;
                };
                let covers = self.wardrobe.get(group).into_iter();
                for region in covers.flat_map(|group| &group.covers) {
                    if !regions.contains(region) {
                        regions.push(region.clone());
                    }
                }
            }
            regions
        })
    }

    /// Every clip it names, with where it names it.
    pub fn clips(&self) -> Vec<(String, &ClipName)> {
        let mut clips: Vec<(String, &ClipName)> = self
            .every_play()
            .flat_map(|(at, _, play)| {
                play.named()
                    .into_iter()
                    .map(move |(within, clip)| (format!("{at}{within}"), clip))
            })
            .collect();
        for (index, hand) in self.hands.iter().enumerate() {
            if let Some(strap) = &hand.strap {
                clips.push((format!("/hands/{index}/strap/as"), &strap.r#as));
            }
            if let Some(clasp) = &hand.clasp {
                clips.push((format!("/hands/{index}/clasp/as"), &clasp.r#as));
            }
        }
        for (index, arm) in self.carries.iter().enumerate() {
            clips.push((format!("/carries/{index}/as"), &arm.r#as));
        }
        clips
    }

    /// The name of everything it plays, always and in each stance.
    pub fn play_names(&self) -> impl Iterator<Item = &PlayName> {
        let plays = std::iter::once(&self.plays).chain(self.stances.values());
        plays.flat_map(|plays| plays.0.keys())
    }

    /// Everything it plays, always and in each stance, with where in its file.
    pub fn every_play(&self) -> impl Iterator<Item = (String, &PlayName, &Play)> {
        fn placed(at: String, plays: &Plays) -> impl Iterator<Item = (String, &PlayName, &Play)> {
            plays
                .0
                .iter()
                .map(move |(name, play)| (format!("{at}/{name}"), name, play))
        }
        placed("/plays".to_owned(), &self.plays).chain(
            self.stances
                .iter()
                .flat_map(|(stance, plays)| placed(format!("/stances/{}", stance.raw()), plays)),
        )
    }
}

/// What a body says of the words it swaps.
#[derive(Deserialize)]
struct Swapping {
    #[serde(default)]
    swap: BTreeMap<String, String>,
}

/// What of a body goes by the names it swaps, `null` where it takes a value away, and all the rest
/// as it stands.
#[derive(Serialize, Deserialize)]
struct Lent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plays: Option<LentPlays>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stances: Option<IndexMap<String, Option<LentPlays>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marks: Option<IndexMap<ClipName, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wardrobe: Option<IndexMap<String, Option<LentGroup>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wears: Option<Vec<String>>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

type LentPlays = IndexMap<String, Option<Play>>;

#[derive(Serialize, Deserialize)]
struct LentGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pieces: Option<IndexMap<String, Option<LentPiece>>>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct LentPiece {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default, skip_serializing_if = "serial::is_false")]
    only_here: bool,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Lent {
    /// Puts every clip and every piece's files under its other name. The marks of a clip count for
    /// its twin too, since what takes them may play either, and a piece that is only for the body
    /// that has it is left behind.
    fn swap(&mut self, swapped: &Swapped) {
        let clip = |name: &ClipName| ClipName(swapped.word(&name.0));
        let plays = self.plays.iter_mut();
        let stances = self.stances.iter_mut().flat_map(IndexMap::values_mut);
        for plays in plays.chain(stances.flatten()) {
            for play in plays.values_mut().flatten() {
                play.renamed(&clip);
            }
        }
        if let Some(marks) = &mut self.marks {
            let twins: Vec<(ClipName, Value)> = marks
                .iter()
                .map(|(name, of)| (clip(name), of.clone()))
                .filter(|(twin, _)| !marks.contains_key(twin))
                .collect();
            marks.extend(twins);
        }
        let groups = self.wardrobe.iter_mut().flat_map(IndexMap::values_mut);
        for pieces in groups.flatten().filter_map(|group| group.pieces.as_mut()) {
            pieces.retain(|key, piece| {
                let left_behind = piece.as_ref().is_some_and(|piece| piece.only_here);
                if let Some(wears) = self.wears.as_mut().filter(|_| left_behind) {
                    wears.retain(|worn| worn != key);
                }
                !left_behind
            });
            for file in pieces
                .values_mut()
                .flatten()
                .flat_map(|piece| &mut piece.files)
            {
                *file = swapped.word(file);
            }
        }
    }
}

/// Words and what stands in their place, the longest first.
pub struct Swapped<'w>(Vec<(&'w str, &'w str)>);

impl Swapped<'_> {
    pub fn of(words: &BTreeMap<String, String>) -> Swapped<'_> {
        let mut pairs: Vec<(&str, &str)> = words
            .iter()
            .filter(|(from, _)| !from.is_empty())
            .map(|(from, to)| (from.as_str(), to.as_str()))
            .collect();
        pairs.sort_by_key(|(from, _)| usize::MAX - from.len());
        Swapped(pairs)
    }

    /// `name` with every word replaced at once, from left to right: what replaces one is not
    /// looked at again.
    pub fn word(&self, name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        let mut rest = name;
        while let Some(next) = rest.chars().next() {
            match self.0.iter().find(|(from, _)| rest.starts_with(from)) {
                Some((from, to)) => {
                    out.push_str(to);
                    rest = &rest[from.len()..];
                }
                None => {
                    out.push(next);
                    rest = &rest[next.len_utf8()..];
                }
            }
        }
        out
    }
}

fn check_shape(body: &BodyDef, cx: &mut RowCheck) {
    let range = |allowed: &RangeInclusive<f64>| (*allowed.start(), *allowed.end());
    let (least, most) = range(&HITBOX_RADII);
    cx.range("/hitbox/radius", body.hitbox.radius.0, least, most, "m");
    let (least, most) = range(&HITBOX_HEIGHTS);
    cx.range("/hitbox/height", body.hitbox.height.0, least, most, "m");
    cx.range("/size", body.size.0, 0.1, 10.0, "a size");
    cx.count("/effects", body.effects.len(), 0, MAX_EFFECTS, "effects");
    let eases = &body.eases;
    for (field, lasts) in [
        ("turn", eases.turn),
        ("crossfade", eases.crossfade),
        ("rest", eases.rest),
        ("shift", eases.shift),
        ("clasp", eases.clasp),
        ("carry", eases.carry),
    ] {
        cx.range(format!("/eases/{field}"), lasts.0, 0.0, 2.0, "s");
    }
}

fn check_plays(body: &BodyDef, cx: &mut RowCheck) {
    if !body.plays.0.contains_key(&PlayName::new(IDLE)) {
        cx.gap("/plays", "nothing to play when idle", "a clip for idle");
    }
    for (at, name, play) in body.every_play() {
        if play.clips().is_empty() {
            cx.gap(
                format!("{at}/clips"),
                format!("{name} has no clip"),
                "a clip to play",
            );
        }
        let Some(turns) = play.turns() else {
            continue;
        };
        let holds = |clip: &ClipName| turns.clips.contains(clip);
        let once = !is_kept_up(name.as_str());
        let resting = RESTING_PLAYS.contains(&name.as_str());
        let [from, to] = turns.times.0;
        if from == 0 || to < from {
            cx.error(
                format!("{at}/times"),
                "no such number of times",
                format!("{from} to {to}"),
                "at least once, and the second no smaller than the first",
            );
        }
        if once && !turns.times.is_once() {
            cx.error(
                format!("{at}/times"),
                "plays once",
                format!("{name} plays once, so its clips don't take turns"),
                "how often a clip repeats only where the body keeps it up",
            );
        }
        if once && !turns.joins.is_empty() {
            cx.error(
                format!("{at}/joins"),
                "plays once",
                format!("{name} plays once, so its clips don't take turns"),
                "clips that join others only where the body keeps it up",
            );
        }
        for (field, way) in [("begins", &turns.begins), ("ends", &turns.ends)] {
            if way.is_some() && !resting {
                cx.error(
                    format!("{at}/{field}"),
                    "not held",
                    format!("{name} is not held"),
                    "a way in and a way out only on what is held: sit, rest or sleep",
                );
            }
        }
        for (index, join) in turns.joins.iter().enumerate() {
            for (end, clip) in [("from", &join.from), ("to", &join.to)] {
                if !holds(clip) {
                    cx.error(
                        format!("{at}/joins/{index}/{end}"),
                        "not one of its clips",
                        clip,
                        "one of the clips it plays",
                    );
                }
            }
            if join.from == join.to {
                cx.error(
                    format!("{at}/joins/{index}/to"),
                    "nothing to join",
                    format!("{} to itself", join.to),
                    "another of the clips it plays",
                );
            }
        }
        for clip in turns.clips_only.keys().filter(|clip| !holds(clip)) {
            cx.error(
                format!("{at}/clips_only/{clip}"),
                "not one of its clips",
                clip,
                "one of the clips it plays",
            );
        }
    }
}

fn check_marks(body: &BodyDef, cx: &mut RowCheck) {
    for (clip, marks) in &body.marks {
        let at = format!("/marks/{clip}");
        cx.count(at.clone(), marks.count(), 0, MAX_CUES, "marks");
        if marks.pace.is_some_and(|pace| pace.0.0 <= 0.0) {
            cx.error(
                format!("{at}/pace"),
                "no ground covered",
                "a clip that covers no ground",
                "a speed above 0",
            );
        }
        let times = [("hit".to_owned(), marks.hit)].into_iter();
        let steps = marks.steps.iter().enumerate();
        let steps = steps.map(|(index, step)| (format!("steps/{index}"), Some(*step)));
        let sounds = marks.sounds.iter().enumerate();
        let sounds = sounds.map(|(index, sound)| (format!("sounds/{index}/at"), sound.at));
        for (field, time) in times.chain(steps).chain(sounds) {
            if let Some(time) = time.filter(|time| time.0 < 0.0) {
                cx.error(
                    format!("{at}/{field}"),
                    "mark before the clip",
                    format!("{} ms", time.0),
                    "a moment from 0 ms",
                );
            }
        }
    }
}

fn check_hands(body: &BodyDef, cx: &mut RowCheck) {
    cx.count("/hands", body.hands.len(), 0, MAX_HANDS, "hands");
    let mut names = BTreeSet::new();
    for (index, hand) in body.hands.iter().enumerate() {
        let at = format!("/hands/{index}/name");
        cx.text(at.clone(), &hand.name, 1, 32);
        if !names.insert(hand.name.as_str()) {
            cx.error(
                at,
                "hand twice",
                format!("two hands are called {}", hand.name),
                "a name for each hand",
            );
        }
    }
}

fn check_moving(body: &BodyDef, cx: &mut RowCheck) {
    if let Some(feet) = &body.feet {
        check_legs("/feet", &feet.legs, cx);
        let steps = [
            ("stride", feet.stride.0 as f32),
            ("lift", feet.lift.0 as f32),
            ("step", feet.step.0),
            ("settle", feet.settle.0),
            ("rise", feet.rise.0 as f32),
            ("pitch", feet.pitch),
            ("roll", feet.roll),
            ("lead", feet.lead),
        ];
        check_steps(
            "/feet",
            steps.map(|(field, value)| (field, Some(value))),
            cx,
        );
        for (index, more) in feet.more.iter().enumerate() {
            let at = format!("/feet/more/{index}");
            check_legs(&at, &more.legs, cx);
            let steps = [
                ("stride", more.stride.map(|stride| stride.0 as f32)),
                ("lift", more.lift.map(|lift| lift.0 as f32)),
                ("step", more.step.map(|step| step.0)),
                ("settle", more.settle.map(|settle| settle.0)),
                ("rise", more.rise.map(|rise| rise.0 as f32)),
                ("pitch", more.pitch),
                ("roll", more.roll),
                ("lead", more.lead),
            ];
            check_steps(&at, steps, cx);
        }
    }
    for (index, spring) in body.springs.iter().enumerate() {
        let at = format!("/springs/{index}");
        cx.range(
            format!("{at}/stiffness"),
            spring.stiffness,
            0.0,
            4.0,
            "a stiffness",
        );
        cx.range(format!("{at}/drag"), spring.drag, 0.0, 1.0, "a drag");
        cx.range(
            format!("{at}/gravity"),
            spring.gravity,
            0.0,
            10.0,
            "a gravity",
        );
    }
    for (index, sway) in body.sways.iter().enumerate() {
        let at = format!("/sways/{index}");
        cx.range(
            format!("{at}/amplitude"),
            sway.amplitude.0,
            0.0,
            1.5,
            "radians",
        );
        cx.range(format!("{at}/hz"), sway.hz.0, 0.05, 10.0, "times a second");
        cx.range(
            format!("{at}/lag"),
            sway.lag,
            0.0,
            4.0,
            "a share of a swing",
        );
    }
    if let Some(squash) = &body.squash {
        let first = [
            ("by_speed", Some(squash.by_speed)),
            ("on_step", Some(squash.on_step)),
            ("ease", Some(squash.ease.0)),
            ("most", Some(squash.most)),
        ];
        check_squash("/squash", first, cx);
        for (index, more) in squash.more.iter().enumerate() {
            let own = [
                ("by_speed", more.by_speed),
                ("on_step", more.on_step),
                ("ease", more.ease.map(|ease| ease.0)),
                ("most", more.most),
            ];
            check_squash(&format!("/squash/more/{index}"), own, cx);
        }
    }
    let (mut springs, mut sways) = (BTreeSet::new(), BTreeSet::new());
    for (index, spring) in body.springs.iter().enumerate() {
        check_driven_once("springs", index, &spring.from, &mut springs, cx);
    }
    for (index, sway) in body.sways.iter().enumerate() {
        check_driven_once("sways", index, &sway.from, &mut sways, cx);
    }
}

fn check_driven_once<'j>(
    list: &str,
    index: usize,
    from: &'j [JointName],
    driven: &mut BTreeSet<&'j JointName>,
    cx: &mut RowCheck,
) {
    for (place, joint) in from.iter().enumerate() {
        if !driven.insert(joint) {
            cx.error(
                format!("/{list}/{index}/from/{place}"),
                "driven twice",
                format!("{joint} {list} twice"),
                "each joint once",
            );
        }
    }
}

fn check_legs(at: &str, legs: &[Vec<JointName>], cx: &mut RowCheck) {
    cx.count(format!("{at}/legs"), legs.len(), 1, 8, "legs");
    for (index, leg) in legs.iter().enumerate() {
        cx.count(format!("{at}/legs/{index}"), leg.len(), 2, 6, "joints");
    }
}

fn check_steps<const N: usize>(
    at: &str,
    steps: [(&'static str, Option<f32>); N],
    cx: &mut RowCheck,
) {
    for (field, value) in steps {
        let Some(value) = value else {
            continue;
        };
        let (least, most, what) = match field {
            "stride" => (0.05, 4.0, "a stride in metres, from"),
            "lift" => (0.0, 1.0, "metres, from"),
            "step" => (0.01, 2.0, "seconds, from"),
            "rise" => (0.0, 2.0, "metres, from"),
            "settle" => (0.0, 2.0, "seconds, from"),
            "lead" => (0.0, 2.0, "strides, from"),
            _ => (0.0, 2.0, "a slope, from"),
        };
        cx.range(format!("{at}/{field}"), value, least, most, what);
    }
}

fn check_squash(at: &str, squash: [(&'static str, Option<f32>); 4], cx: &mut RowCheck) {
    for (field, value) in squash {
        let Some(value) = value else {
            continue;
        };
        let (most, what) = match field {
            "ease" => (2.0, "seconds, from"),
            "most" => (0.95, "a share of its height, from"),
            _ => (1.0, "a squash, from"),
        };
        cx.range(format!("{at}/{field}"), value, 0.0, most, what);
    }
}

fn check_dress(body: &BodyDef, cx: &mut RowCheck) {
    let mut slots = BTreeSet::new();
    for (index, slot) in body.slots.iter().enumerate() {
        let at = format!("/slots/{index}");
        cx.text(at.clone(), slot.as_str(), 1, 32);
        if !slots.insert(slot) {
            cx.error(at, "slot twice", slot, "each slot once");
        }
    }
    for (paint, of) in &body.paints {
        let at = format!("/paints/{paint}");
        cx.text(at.clone(), paint.as_str(), 1, 32);
        cx.text(format!("{at}/label"), &of.label, 0, 32);
        for (index, swatch) in of.swatches.iter().enumerate() {
            cx.text(format!("{at}/swatches/{index}/label"), &swatch.label, 1, 32);
        }
    }
    let mut keys = BTreeSet::new();
    for (group, of) in &body.wardrobe {
        let at = format!("/wardrobe/{group}");
        cx.text(at.clone(), group.as_str(), 1, 32);
        cx.text(format!("{at}/label"), &of.label, 0, 32);
        for (key, piece) in &of.pieces {
            let at = format!("{at}/pieces/{key}");
            if !keys.insert(key) {
                cx.error(
                    at.clone(),
                    "piece twice",
                    format!("two pieces are called {key}"),
                    "a key of its own for each piece of the wardrobe",
                );
            }
            if piece.files.is_empty() {
                cx.gap(
                    format!("{at}/files"),
                    format!("{key} has no model"),
                    "a model",
                );
            }
            let pictured = matches!(piece.texture, Some(PieceTexture::Picture(_)));
            if !piece.masks.is_empty() && !pictured {
                cx.error(
                    format!("{at}/masks"),
                    "masks without a picture",
                    "masks that lie on a picture of the piece's own",
                    "a picture of its own to lie on",
                );
            }
        }
    }
    let known = |key: &PieceKey| body.pieces().any(|(_, piece, _)| piece == key);
    cx.count("/wears", body.wears.len(), 0, MAX_PIECES, "pieces");
    let mut worn = BTreeSet::new();
    for (index, piece) in body.wears.iter().enumerate() {
        if !worn.insert(piece) {
            cx.error(
                format!("/wears/{index}"),
                "piece twice",
                piece,
                "each piece once",
            );
        } else if !known(piece) {
            let error = rigging::unknown(
                "piece",
                piece.as_str(),
                body.pieces().map(|(_, key, _)| key),
            );
            cx.problem(format!("/wears/{index}"), error);
        }
    }
    super::look::check_options(body, cx);
}

//! What the bodies that stand in the world are made of once they are built: the names they go by,
//! the hands an item hangs from, the turns the clips of a play take, the moments marked on them,
//! and the layers that move a body where keyframes are not enough.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Action;
use super::stance::StanceId;
use crate::core::audio::playback::SfxId;
use crate::core::content::gltf::Misfit;
use crate::core::content::{ContentProblem, GameText, SchemaMark, read_word};
use crate::core::math::{Rgb, Rng, smoothstep};
use crate::core::render::ClipTurn;
use crate::core::render::world::layers::Gait;
use crate::core::units::{Degrees, Hertz, Meters, Millis, Radians, Seconds};

/// What a name of a body's field names, which a form offers the names of to pick from. A field
/// carries its kind in its schema as the kind's marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    Move,
    Gesture,
    Play,
    Clip,
    Joint,
    Group,
    Piece,
    Region,
    Slot,
    Tint,
    LookOption,
}

impl NameKind {
    const ALL: [NameKind; 11] = [
        NameKind::Move,
        NameKind::Gesture,
        NameKind::Play,
        NameKind::Clip,
        NameKind::Joint,
        NameKind::Group,
        NameKind::Piece,
        NameKind::Region,
        NameKind::Slot,
        NameKind::Tint,
        NameKind::LookOption,
    ];

    /// The mark a field of this kind of name carries in its schema.
    pub fn mark(self) -> SchemaMark {
        match self {
            NameKind::Move => SchemaMark::Move,
            NameKind::Gesture => SchemaMark::Gesture,
            NameKind::Joint => SchemaMark::Joint,
            NameKind::Play => SchemaMark::Play,
            NameKind::Clip => SchemaMark::Clip,
            NameKind::Group => SchemaMark::Group,
            NameKind::Piece => SchemaMark::Piece,
            NameKind::Region => SchemaMark::Region,
            NameKind::Slot => SchemaMark::Slot,
            NameKind::Tint => SchemaMark::Tint,
            NameKind::LookOption => SchemaMark::LookOption,
        }
    }

    /// The kind whose mark is `mark`.
    pub fn of_mark(mark: SchemaMark) -> Option<NameKind> {
        NameKind::ALL.into_iter().find(|kind| kind.mark() == mark)
    }

    pub(super) fn set_on(self, schema: &mut schemars::Schema) {
        self.mark().set(schema, true);
    }
}

/// The kind the words are of that a motion is asked for by, which means one only where a body plays it.
pub(super) const PLAY: &str = "play";

fn read_name<'de, D: serde::Deserializer<'de>>(
    kind: Option<NameKind>,
    from: D,
) -> Result<String, D::Error> {
    match kind {
        Some(NameKind::Play | NameKind::Move | NameKind::Gesture) => read_word(PLAY, from),
        _ => String::deserialize(from),
    }
}

macro_rules! name_type {
    ($(#[$doc:meta])* $name:ident, $kind:expr) => {
        name_type!(@named [$(#[$doc])*] [#[schemars(transform = |schema: &mut schemars::Schema| $kind.set_on(schema))]] $name, Some($kind));
    };
    ($(#[$doc:meta])* $name:ident) => {
        name_type!(@named [$(#[$doc])*] [] $name, None);
    };
    (@named [$(#[$doc:meta])*] [$(#[$marked:meta])*] $name:ident, $kind:expr) => {
        $(#[$doc])*
        #[derive(
            JsonSchema, Serialize, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash,
        )]
        #[serde(transparent)]
        $(#[$marked])*
        pub struct $name(pub String);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<$name, D::Error> {
                read_name($kind, from).map($name)
            }
        }

        impl $name {
            pub fn new(name: impl Into<String>) -> $name {
                $name(name.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

name_type!(
    /// A clip of a body, by its name in the body's model or in a file of clips the body plays.
    ClipName,
    NameKind::Clip
);
name_type!(
    /// What a body plays something under: one of the names the engine asks for, a move or a gesture.
    PlayName,
    NameKind::Play
);
name_type!(
    /// A swing a skill asks for by name, which a body plays a clip of its own for.
    MoveName,
    NameKind::Move
);
name_type!(
    /// A gesture a body makes by name: a line said with an expression of the same name, or an emote,
    /// such as a wave.
    GestureName,
    NameKind::Gesture
);
name_type!(
    /// A joint of a body, by its name in the model.
    JointName,
    NameKind::Joint
);
name_type!(
    /// The key of a group of a body's pieces.
    PieceGroupKey,
    NameKind::Group
);
name_type!(
    /// The key of one of a body's pieces.
    PieceKey,
    NameKind::Piece
);
name_type!(
    /// A word for a part of the surface of a body, which pieces cover or hide.
    BodyRegion,
    NameKind::Region
);
name_type!(
    /// A place on a body an item is worn besides its hands, such as its chest or its head, in the
    /// word a player reads.
    EquipmentSlot,
    NameKind::Slot
);
name_type!(
    /// The key of a colour a body is painted in, such as that of its skin or its hair.
    TintName,
    NameKind::Tint
);
name_type!(
    /// One of the things players choose of a look: the body, its size, or what a group of pieces or
    /// a paint is called.
    LookOptionKey,
    NameKind::LookOption
);

impl LookOptionKey {
    /// Which body it is.
    pub const BODY: &'static str = "body";
    /// How large it stands.
    pub const SIZE: &'static str = "size";
}

impl From<&MoveName> for PlayName {
    fn from(name: &MoveName) -> PlayName {
        PlayName(name.0.clone())
    }
}

impl From<&GestureName> for PlayName {
    fn from(name: &GestureName) -> PlayName {
        PlayName(name.0.clone())
    }
}

/// A colour offered to players for a paint, with what they call it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Swatch {
    /// What players call the colour.
    pub label: GameText,
    /// The colour itself.
    pub colour: Rgb,
}

/// Colours by the tint each paints.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
#[schemars(transform = |schema: &mut schemars::Schema| {
    let mut names = schemars::Schema::default();
    names.insert("type".to_owned(), "string".into());
    NameKind::Tint.set_on(&mut names);
    schema.insert("propertyNames".to_owned(), names.into());
})]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Colours(pub BTreeMap<TintName, Rgb>);

impl Colours {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// These colours laid over `beneath`: a tint these name takes their colour, any other keeps
    /// the one beneath.
    pub fn over(&self, beneath: &Colours) -> Colours {
        let mut colours = beneath.clone();
        colours
            .0
            .extend(self.0.iter().map(|(tint, colour)| (tint.clone(), *colour)));
        colours
    }
}

/// How a body moves from one way of standing to the next: how long it takes, and how one clip
/// blends into another.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct BodyEasing {
    /// How long it takes to turn round.
    #[schemars(title = "Turns round in")]
    pub turn: Seconds,
    /// How long one motion takes to blend into the next.
    #[schemars(title = "One motion to the next")]
    pub crossfade: Seconds,
    /// How long one motion at rest takes to blend into another: idling, talking, gesturing and
    /// resting.
    #[schemars(title = "Into and out of a rest")]
    pub rest: Seconds,
    /// How long one clip takes to give way to the next of those that take turns.
    #[schemars(title = "One clip to the next")]
    pub shift: Seconds,
    /// How long a hand takes to close on what it takes up.
    #[schemars(title = "Closes its fingers in")]
    pub clasp: Seconds,
    /// How long an arm takes to come to the pose it is held in.
    #[schemars(title = "Holds its arm up in")]
    pub carry: Seconds,
    /// Whether a blend gathers and settles, or runs at one pace.
    #[schemars(title = "Blends")]
    #[schemars(extend("default" = BlendCurve::default()))]
    #[serde(default, skip_serializing_if = "BlendCurve::is_eased")]
    pub curve: BlendCurve,
}

/// How a blend from one clip into another runs over its time: at one pace, or gathering and then
/// settling.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendCurve {
    /// Gathering, then settling.
    #[default]
    Eased,
    /// At one pace.
    Even,
}

impl BlendCurve {
    fn is_eased(&self) -> bool {
        *self == BlendCurve::Eased
    }

    /// How far a blend has come once `along` of its time, from 0 to 1, has passed.
    pub fn at(self, along: f32) -> f32 {
        match self {
            BlendCurve::Even => along.clamp(0.0, 1.0),
            BlendCurve::Eased => smoothstep(0.0, 1.0, along),
        }
    }
}

/// A displacement in a joint's own frame: metres along its x, y and z.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LocalOffset(pub [Meters; 3]);

/// A turn in a joint's own frame: degrees about its x, y and z, applied in that order.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LocalTurn(pub [Degrees; 3]);

impl LocalOffset {
    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|axis| axis.0 == 0.0)
    }

    pub fn array(self) -> [f32; 3] {
        self.0.map(|axis| axis.0 as f32)
    }
}

impl LocalTurn {
    pub fn is_zero(&self) -> bool {
        self.0.iter().all(Degrees::is_zero)
    }

    pub fn array(self) -> [f32; 3] {
        self.0.map(|axis| axis.0)
    }
}

/// A hand of a body as it is built: the joint an item hangs from, and the grip frame on it, `offset`
/// and `turn` in the joint's own frame, which every hand of every body lays out alike so an item's
/// grip holds in any of them: the origin where a handle sits in the closed fist, +X toward the
/// fingertips, +Y along the handle out of the thumb's side, and +Z out of the back of the hand.
/// Grips are fitted to hands whose frame that lays out with a turn; a hand that mirrors them, as a
/// left hand mirrors a right, is `mirrored`: its `offset` and `turn` lay out +X and +Y, its +Z is the
/// mirror of the one they would give, and what it holds is turned over to fit it as the item's grip
/// says.
#[derive(Clone, Debug, PartialEq)]
pub struct Hand {
    pub name: String,
    pub joint: JointName,
    pub offset: LocalOffset,
    pub turn: LocalTurn,
    pub mirrored: bool,
    /// The pose the arm is held in under a prop strapped to it, from the joint the hand's own
    /// hangs from. A hand without one holds such a prop in its fist.
    pub strap: Option<ClipName>,
    pub clasp: Option<Clasp>,
    /// The joint what is held steady is kept off.
    pub chest: Option<JointName>,
}

/// How a hand's fingers close on an item it holds: each joint from the root of each finger down,
/// as `clip` turns it at its first moment, over whatever else the body plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Clasp {
    pub clip: ClipName,
    pub fingers: Vec<JointName>,
}

/// What a body plays for one thing it does: a clip, or several taking turns, a looping one moving on
/// once its clip has played through as often as its turn has it, and one that plays once each time
/// it is played.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipCell {
    /// At least one.
    pub clips: Vec<KeptClip>,
    /// Whether they play in the order listed, rather than any but the one just played.
    pub in_turn: bool,
    pub times: Times,
    pub joins: Vec<ClipJoin>,
    /// What plays once on the way into a resting pose, and on the way out.
    pub begins: Option<Box<ClipCell>>,
    pub ends: Option<Box<ClipCell>>,
}

/// A clip as a cell plays it, on the whole body or kept to a part of it.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptClip {
    pub clip: ClipName,
    pub only: Option<KeptTo>,
}

/// A part of a body some clip is kept to, by its place among those of its rig.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeptTo(pub usize);

/// A clip that carries a body from where one of its cell's clips leaves it to where another takes
/// it up.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipJoin {
    pub from: ClipName,
    pub to: ClipName,
    pub clip: ClipName,
}

/// How often a clip repeats on its turn: as many times as each turn draws between the two.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Times(pub [u32; 2]);

impl Default for Times {
    fn default() -> Times {
        Times([1, 1])
    }
}

impl Times {
    pub fn is_once(&self) -> bool {
        *self == Times::default()
    }

    fn drawn(self, rng: &mut Rng) -> u32 {
        let [from, to] = self.0;
        let from = from.max(1);
        rng.rand_range(from..to.max(from) + 1)
    }
}

/// A clip a cell plays at one of its picks, and the part it is kept to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickedClip<'a> {
    pub clip: &'a ClipName,
    pub only: Option<KeptTo>,
}

impl ClipCell {
    /// The clip picked at `pick`: one of the cell's own, past them one of its joins, kept to the
    /// part of the clip it leads to, or the first when there is none there.
    pub fn nth(&self, pick: usize) -> PickedClip<'_> {
        fn own(kept: &KeptClip) -> PickedClip<'_> {
            PickedClip {
                clip: &kept.clip,
                only: kept.only,
            }
        }
        match self.clips.get(pick) {
            Some(kept) => own(kept),
            None => self
                .joins
                .get(pick - self.clips.len())
                .map(|join| PickedClip {
                    clip: &join.clip,
                    only: self.place_of(&join.to).and_then(|to| self.clips[to].only),
                })
                .unwrap_or_else(|| own(&self.clips[0])),
        }
    }

    fn place_of(&self, clip: &ClipName) -> Option<usize> {
        self.clips.iter().position(|own| own.clip == *clip)
    }

    /// The clip to pick after `last`, the one picked before it, if any.
    pub fn after(&self, last: Option<usize>, rng: &mut Rng) -> usize {
        let count = self.clips.len() as u32;
        match (self.in_turn, last) {
            _ if count <= 1 => 0,
            (true, None) => 0,
            (true, Some(last)) => (last + 1) % count as usize,
            (false, None) => rng.rand_range(0..count) as usize,
            (false, Some(last)) => {
                let other = rng.rand_range(0..count - 1) as usize;
                if other >= last { other + 1 } else { other }
            }
        }
    }

    /// The turn a looping cell takes after the one that played the clip picked at `last`, if any:
    /// the next of its clips for as often as it repeats, by way of the join from the last to it,
    /// played through once, where the cell has one.
    pub fn turn_after(&self, last: Option<usize>, rng: &mut Rng) -> ClipTurn {
        let own = |pick: usize, rng: &mut Rng| ClipTurn {
            pick,
            plays: self.times.drawn(rng),
        };
        let led = last
            .and_then(|last| last.checked_sub(self.clips.len()))
            .and_then(|led| self.joins.get(led));
        if let Some(join) = led {
            return own(self.place_of(&join.to).unwrap_or(0), rng);
        }
        let pick = self.after(last, rng);
        let between = last.and_then(|last| {
            let (from, to) = (&self.clips.get(last)?.clip, &self.clips[pick].clip);
            self.joins
                .iter()
                .position(|join| join.from == *from && join.to == *to)
        });
        match between {
            Some(join) => ClipTurn {
                pick: self.clips.len() + join,
                plays: 1,
            },
            None => own(pick, rng),
        }
    }

    /// Whether the clip picked at `pick` joins two of the cell's own.
    pub fn transits(&self, pick: usize) -> bool {
        pick >= self.clips.len()
    }

    /// Every clip the cell plays, its joins and its ways in and out among them.
    pub fn names(&self) -> Vec<&ClipName> {
        let ways = self.begins.iter().chain(&self.ends);
        self.clips
            .iter()
            .map(|kept| &kept.clip)
            .chain(self.joins.iter().map(|join| &join.clip))
            .chain(ways.flat_map(|way| way.names()))
            .collect()
    }
}

/// A moment on a clip that matters to the game: a foot coming down, the hit landing, a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cue {
    /// How far into the clip the moment is.
    pub at: Millis,
    /// A foot comes down.
    pub step: bool,
    /// The blow lands.
    pub apex: bool,
    pub sound: Option<SfxId>,
}

/// Motion a client draws over a body's clips where keyframes are not enough, while the actions it
/// lists play: never a hit, a reach or a position the game reasons about.
#[derive(Clone, Debug, PartialEq)]
pub enum Layer {
    /// Plants each leg's foot where it touched the ground and steps it in an arc once the body has
    /// moved a stride on; the body rides the planted feet.
    Feet {
        /// Each leg's joints from the hip down to the foot, a chain down the tree.
        legs: Vec<Vec<JointName>>,
        gait: Gait,
        /// How far a foot's spot drifts from where it stands before it steps.
        stride: Meters,
        /// How high a stepping foot is lifted.
        lift: Meters,
        /// How long a foot is in the air.
        step: Seconds,
        /// How far past the spot the clip would put it a stepping foot lands, in strides, so it
        /// doesn't step again at once.
        lead: f32,
        /// How far the planted feet may raise or lower the body.
        rise: Meters,
        /// How steeply the planted feet may tilt the body nose up or down, as a slope.
        pitch: f32,
        /// How steeply the planted feet may tilt the body to its side, as a slope.
        roll: f32,
        /// How quickly the body settles onto its planted feet: the time it takes to go most of the
        /// way.
        settle: Seconds,
        during: Vec<Action>,
    },
    /// Springs the joints under `from` behind the body; with `follow`, each trails the one before
    /// along the path the body went.
    Chain {
        from: JointName,
        follow: bool,
        stiffness: f32,
        drag: f32,
        gravity: f32,
        during: Vec<Action>,
    },
    /// Sways the joints under `from` in a wave travelling down the chain, growing toward its end.
    Wave {
        from: JointName,
        amplitude: Radians,
        hz: Hertz,
        lag: f32,
        during: Vec<Action>,
    },
    /// Squashes a joint by the body's speed and on each step, keeping its volume.
    Squash {
        joint: JointName,
        by_speed: f32,
        on_step: f32,
        ease: Seconds,
        most: f32,
        during: Vec<Action>,
    },
    /// Holds the joints under `from` as `clip` turns them at its first moment, over whatever else
    /// plays, while the body is in one of `stances`: an arm that carries a lantern through a walk.
    Carry {
        from: JointName,
        clip: ClipName,
        /// The stance the arm is carried in, then every one made of it that no other arm is
        /// carried in first.
        stances: Vec<StanceId>,
        ease: Seconds,
        during: Vec<Action>,
    },
}

impl Layer {
    pub fn during(&self) -> &[Action] {
        match self {
            Layer::Feet { during, .. }
            | Layer::Chain { during, .. }
            | Layer::Wave { during, .. }
            | Layer::Squash { during, .. }
            | Layer::Carry { during, .. } => during,
        }
    }
}

/// A rig is drawn, and every clip played on it posed, for every body on it.
pub const MAX_JOINTS: usize = 64;
pub const MAX_HANDS: usize = 9;
pub const MIN_CLIP: Millis = Millis(100.0);
pub const MAX_CLIP: Millis = Millis(60_000.0);
pub const MAX_CUES: usize = 32;

/// The problem a misfit is, in `file` against the rig of `rig`.
pub fn misfit_problem(file: &str, rig: &str, misfit: &Misfit) -> ContentProblem {
    ContentProblem::new(
        "joint rests off",
        format!(
            "{file}: its joint `{}` rests {:.1}° and {:.1} mm off that of {rig}",
            misfit.joint,
            misfit.turn.0,
            misfit.shift.0 * 1000.0
        ),
        "at most 2° and 2 mm, so the skin moves with the body",
    )
}

/// Where a play was found: in what the body plays in its stance, in what it plays always, or as
/// what stands in for a name it doesn't have: the attack for a move, idling for a gesture.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Rung {
    Stance,
    Always,
    Fallback,
}

//! Who lives somewhere and comes back: creatures, people, and what is harvested and grows again.
//! One stands at a spot, many live within an outline, or as many as fit a square kilometre live
//! all over the area; or a life comes in rounds, one after another.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::group::LaidBy;
use super::prop::MAX_POLYGON_POINTS;
use super::sky::SkyCondition;
use super::terrain::TerrainDef;
use super::thing::shown_when;
use super::{LaidModule, Resident, TerrainId};
use crate::core::content::{Content, RowCheck, SchemaMark, locate, serial};
use crate::core::geometry::boxed;
use crate::core::math::Pos;
use crate::core::script::{Expr, NodeDoes, Script, YesNoFormula};
use crate::core::units::{Degrees, Meters, PerSquareKm, Seconds, Storey};
use crate::systems::actor::Pose;
use crate::systems::area::prop::PropDef;
use crate::systems::liquid::{LiquidDef, LiquidId};
use crate::systems::npc::NpcDef;
use crate::systems::population::{
    Lives, LivesIn, LivesOn, MOST_COUNTED, Population, SpawnShare, Spawns,
};
use crate::systems::spawner::{Schedule, Spawner, SpawnerWave, round_named};

/// What a share under a condition that asks about whoever looks is told.
pub(super) const LIVES_FOR_EVERYONE: &str =
    "Who lives here is the same for everyone. Ask only about the hour and the weather.";

/// What a life or a line of one that names nobody lacks.
const WHO_LIVES: &str = "a creature, or what is harvested";

/// Who lives somewhere and comes back. Where follows from what it states: `at` is one who stands
/// there, `outline` many who live in it, and neither many who live wherever the area has ground
/// for them.
#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Life {
    /// What steps hear and wake it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("no step hears it"))]
    pub name: Option<String>,
    /// Who lives here, each as likely as its share.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub who: Vec<LifeShare>,
    /// Where the one stands.
    #[schemars(with = "Option<serial::PosRow>")]
    #[serde(
        default,
        serialize_with = "serial::opt_pos",
        deserialize_with = "serial::opt_pos_from",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = SchemaMark::Blank.with("not one place"))]
    pub at: Option<Pos<Meters>>,
    /// Which way the one faces.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub facing: Degrees,
    /// How the one holds itself while it has nothing to do.
    #[schemars(extend("default" = Pose::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub pose: Pose,
    /// The storey the one stands on: the ground's, or a floor laid over it.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    pub storey: Storey,
    /// The one is there only for the players it holds for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("for everyone"))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(transform = SchemaMark::Condition.with(true))]
    pub when: Option<YesNoFormula>,
    /// The ground they live in. Without it, and without a place to stand, they live wherever the
    /// area has ground for them.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        default,
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub outline: Vec<Pos<Meters>>,
    /// How many live in the outline.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("by thickness"))]
    pub count: Option<u32>,
    /// How many live on a square kilometre of the ground they live on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("by count"))]
    pub per_square_km: Option<PerSquareKm>,
    /// The terrains, or the liquids, they live on; any ground they can stand on without.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub lives_on: Vec<LifeGround>,
    /// Whether they lie afloat on any liquid that isn't walked on.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub on_water: bool,
    /// How long after one fell it is back.
    #[serde(default, skip_serializing_if = "ComesBack::is_as_game")]
    #[schemars(with = "Option<Seconds>")]
    #[schemars(transform = SchemaMark::Blank.with("as the game says"))]
    pub respawn: ComesBack,
    /// The rounds they come in, one after another, in place of standing here all along.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waves: Option<LifeWaves>,
    /// What the area does as its rounds begin and are cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nothing happens"))]
    pub script: Option<Script>,
}

/// One kind of creature or harvest of a life or a round, as likely as its share among the others.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Creature")]
pub struct LifeShare {
    /// The creature that lives here, or what is harvested here.
    #[schemars(with = "LifeKind")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<LifeKind>,
    /// How common it is compared with the others.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub share: u32,
    /// The sky it is out under, its share counting for as much as the condition holds; always
    /// without one. What stands of it once it holds no longer leaves at once, but for what is in
    /// combat, which leaves once its fight is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("under any sky"))]
    pub when: Option<SkyCondition>,
}

crate::named_by_kind! {
    /// What lives: a creature, or what is harvested and grows again.
    pub enum LifeKind { Npc(NpcDef), Prop(PropDef) }
}

crate::named_by_kind! {
    /// What it lives on: ground of a terrain, or afloat on a liquid.
    pub enum LifeGround { Terrain(TerrainDef), Liquid(LiquidDef) }
}

/// How long after one fell it is back: as the game says, after a time of its own, or not while
/// its ground is held, written as `null`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Option<Seconds>", into = "Option<Seconds>")]
pub enum ComesBack {
    #[default]
    AsGame,
    After(Seconds),
    Never,
}

impl From<Option<Seconds>> for ComesBack {
    fn from(after: Option<Seconds>) -> ComesBack {
        after.map_or(ComesBack::Never, ComesBack::After)
    }
}

impl From<ComesBack> for Option<Seconds> {
    fn from(comes_back: ComesBack) -> Option<Seconds> {
        comes_back.after(|| None)
    }
}

impl ComesBack {
    fn is_as_game(&self) -> bool {
        *self == ComesBack::AsGame
    }

    /// How long after a fall, in a game whose own time is `game`.
    pub fn after(self, game: impl FnOnce() -> Option<Seconds>) -> Option<Seconds> {
        match self {
            ComesBack::AsGame => game(),
            ComesBack::After(after) => Some(after),
            ComesBack::Never => None,
        }
    }
}

/// The rounds a life comes in, one at a time.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeWaves {
    /// The rounds, each begun once the one before it is cleared.
    pub rounds: Vec<LifeRound>,
    /// How long after one round is cleared the next begins.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub pause: Seconds,
    /// Whether nothing appears until a step wakes the life by its name.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub waits: bool,
    /// In which order the rounds take their turns.
    #[schemars(extend("default" = Schedule::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub order: Schedule,
    /// Whether a cleared round may come again, so the rounds never end.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub again: bool,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeRound {
    /// Who comes in this round, each as likely as its share.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub who: Vec<LifeShare>,
    /// How many come before the round is cleared.
    #[schemars(extend("default" = RoundCount::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub count: RoundCount,
    /// How many are alive at a time; all of them without. A fallen one's place fills again once
    /// its life's own come back.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("all"))]
    pub at_once: Option<u32>,
}

/// How many a round brings in all.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RoundCount {
    #[schemars(title = "A number")]
    Of(u32),
    Without(EndlessRound),
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndlessRound {
    Endless,
}

impl Default for RoundCount {
    fn default() -> RoundCount {
        RoundCount::Of(1)
    }
}

impl RoundCount {
    fn of(self) -> Option<u32> {
        match self {
            RoundCount::Of(count) => Some(count),
            RoundCount::Without(EndlessRound::Endless) => None,
        }
    }
}

impl LifeRound {
    fn at_once(&self) -> Option<u32> {
        self.at_once.or(self.count.of())
    }
}

impl Life {
    /// Where on the ground it lives: its spot, or the middle of its outline; none for one over all
    /// the area's ground.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        self.at.or_else(|| {
            (!self.outline.is_empty()).then(|| {
                crate::core::math::Rect::from_points(self.outline.iter().copied()).center()
            })
        })
    }

    /// The points that place it on the ground.
    pub fn points_mut(&mut self) -> impl Iterator<Item = &mut Pos<Meters>> {
        self.at.iter_mut().chain(&mut self.outline)
    }

    /// Every share of it and of its rounds, with where each is written.
    pub fn shares(&self) -> impl Iterator<Item = (String, &LifeShare)> {
        let rounds = self.waves.iter().flat_map(|waves| &waves.rounds);
        let of_rounds = rounds
            .enumerate()
            .map(|(round, held)| (format!("/waves/rounds/{round}/who"), &held.who));
        std::iter::once(("/who".to_owned(), &self.who))
            .chain(of_rounds)
            .flat_map(|(at, who)| {
                who.iter()
                    .enumerate()
                    .map(move |(index, share)| (format!("{at}/{index}"), share))
            })
    }

    /// What the area keeps for it, in a game whose fallen are back after `respawn` where nothing
    /// else says: nothing for one that says too little to live.
    pub(super) fn lowered(
        &self,
        content: &Content,
        pointer: &str,
        respawn: impl FnOnce() -> Option<Seconds>,
        cx: &mut RowCheck,
    ) -> Vec<LaidModule> {
        let respawn = self.respawn.after(respawn);
        let Some(waves) = &self.waves else {
            let shown = shown_when(content, self.when.as_deref(), pointer, cx);
            return self.standing(shown, respawn).into_iter().collect();
        };
        let Some(spawner) = self.in_rounds(waves, respawn) else {
            return Vec::new();
        };
        let does = self.script.clone().map(LaidModule::Rounds);
        std::iter::once(LaidModule::Spawner(spawner))
            .chain(does)
            .collect()
    }

    fn standing(&self, shown: Option<Expr>, respawn: Option<Seconds>) -> Option<LaidModule> {
        let spot = match self.at {
            Some(at) => match self.who.as_slice() {
                [
                    LifeShare {
                        what: Some(LifeKind::Npc(npc)),
                        ..
                    },
                ] => {
                    return Some(LaidModule::Resident(Resident {
                        npc: *npc,
                        at,
                        storey: self.storey,
                        facing: self.facing,
                        pose: self.pose,
                        shown,
                        respawn,
                    }));
                }
                _ => Some(LivesIn::Spot(at)),
            },
            None => None,
        };
        if self.who.iter().all(|share| share.what.is_none()) {
            return None;
        }
        let (within, count) = match spot {
            Some(spot) => (spot, Some(1)),
            None if self.outline.is_empty() => (LivesIn::Everywhere, None),
            None => (LivesIn::Outline(self.outline.clone()), self.count),
        };
        if count.is_none() && self.per_square_km.is_none() {
            return None;
        }
        Some(LaidModule::Population(Lives {
            population: self.population(&self.who, respawn),
            within,
            count,
        }))
    }

    fn in_rounds(&self, waves: &LifeWaves, respawn: Option<Seconds>) -> Option<Spawner> {
        let rounds: Option<Vec<SpawnerWave>> = waves
            .rounds
            .iter()
            .map(|round| {
                Some(SpawnerWave {
                    population: self.population(&round.who, respawn),
                    size: round.count.of(),
                    max_spawned_at_once: round.at_once()?,
                })
            })
            .collect();
        Some(Spawner {
            name: self.name.clone(),
            populations: rounds.filter(|rounds| !rounds.is_empty())?,
            schedule: waves.order,
            repopulate: waves.again,
            delay_between: waves.pause,
            dormant: waves.waits,
            within: match self.outline.as_slice() {
                [] => LivesIn::Everywhere,
                outline => {
                    boxed(outline).map_or_else(|| LivesIn::Outline(outline.to_vec()), LivesIn::Box)
                }
            },
        })
    }

    fn population(&self, who: &[LifeShare], respawn: Option<Seconds>) -> Population {
        let terrains: Vec<TerrainId> = (self.lives_on.iter())
            .filter_map(|ground| match ground {
                LifeGround::Terrain(terrain) => Some(*terrain),
                LifeGround::Liquid(_) => None,
            })
            .collect();
        let liquids: Vec<LiquidId> = (self.lives_on.iter())
            .filter_map(|ground| match ground {
                LifeGround::Liquid(liquid) => Some(*liquid),
                LifeGround::Terrain(_) => None,
            })
            .collect();
        Population {
            spawns: who
                .iter()
                .filter_map(|share| {
                    Some(SpawnShare {
                        what: match share.what? {
                            LifeKind::Npc(npc) => Spawns::Npc { npc },
                            LifeKind::Prop(resource) => Spawns::Resource { resource },
                        },
                        share: share.share,
                        when: share.when.clone(),
                    })
                })
                .collect(),
            lives_on: match () {
                () if self.on_water => Some(LivesOn::Water),
                () if !liquids.is_empty() => Some(LivesOn::Liquids(liquids)),
                () if !terrains.is_empty() => Some(LivesOn::Terrains(terrains)),
                () => None,
            },
            per_square_km: self.per_square_km.unwrap_or_default(),
            respawn,
        }
    }

    /// Whether what it is made of lies afloat on liquid.
    fn afloat(&self) -> bool {
        self.on_water
            || (self.lives_on.iter()).any(|ground| matches!(ground, LifeGround::Liquid(_)))
    }

    /// Holds the life at `pointer`, laid `by` its area where that is known, to its rules.
    pub(super) fn check(&self, pointer: &str, by: Option<&dyn LaidBy>, cx: &mut RowCheck) {
        if let Some(name) = &self.name {
            cx.text(format!("{pointer}/name"), name, 1, 40);
        }
        self.check_where(pointer, cx);
        self.check_ground(pointer, by, cx);
        if let ComesBack::After(respawn) = self.respawn {
            cx.at_least(format!("{pointer}/respawn"), respawn.0, 0.0, "seconds");
        }
        if self.script.is_some() && self.waves.is_none() {
            cx.error(
                format!("{pointer}/script"),
                "a script nothing begins",
                "a script beside no rounds",
                "Its rounds begin its script. Have it come in rounds.",
            );
        }
        match &self.waves {
            None => self.check_who(&format!("{pointer}/who"), &self.who, cx),
            Some(waves) => self.check_waves(pointer, waves, cx),
        }
        let follows = self.shares().find(|(_, share)| share.when.is_some());
        if let Some((at, _)) = follows
            && self.respawn == ComesBack::Never
        {
            cx.error(
                format!("{pointer}/respawn"),
                "needs a respawn",
                format!("null, and {at} follows the sky"),
                "It comes and goes with the hour, so it needs a time to come back in.",
            );
        }
    }

    fn check_where(&self, pointer: &str, cx: &mut RowCheck) {
        let stands = self.at.is_some();
        if stands && !self.outline.is_empty() {
            cx.error(
                format!("{pointer}/outline"),
                "stands and lives",
                "a spot and an outline",
                "One stands here, or many live in the outline.",
            );
        }
        if self.count.is_some() && self.per_square_km.is_some() {
            cx.error(
                format!("{pointer}/per_square_km"),
                "counted twice",
                "a count and so many a km²",
                "Say how many, or how many a km².",
            );
        }
        let counted = self.count.is_some() || self.per_square_km.is_some();
        let count_only = |field: &str, cx: &mut RowCheck| {
            cx.error(
                format!("{pointer}/{field}"),
                "a number nothing reads",
                field,
                if stands {
                    "One stands here, or many live in the outline."
                } else {
                    "Each round says how many it brings."
                },
            );
        };
        match (&self.waves, stands) {
            (None, false) => {
                if !counted || self.outline.is_empty() && self.per_square_km.is_none() {
                    cx.error(
                        pointer,
                        "no number",
                        "nothing that says how many",
                        "How many live here?",
                    );
                }
            }
            _ => {
                if self.count.is_some() {
                    count_only("count", cx);
                }
                if self.per_square_km.is_some() {
                    count_only("per_square_km", cx);
                }
            }
        }
        if self.waves.is_some() && stands {
            cx.error(
                format!("{pointer}/at"),
                "rounds at a spot",
                "a spot and rounds",
                "Rounds come in an outline, or everywhere.",
            );
        }
        if let Some(count) = self.count {
            cx.range(
                format!("{pointer}/count"),
                count,
                1,
                MOST_COUNTED,
                "to live",
            );
        }
        if let Some(PerSquareKm(thick)) = self.per_square_km
            && thick <= 0.0
        {
            cx.error(
                format!("{pointer}/per_square_km"),
                "out of range",
                thick,
                "more than 0 a km²",
            );
        }
        if !self.outline.is_empty() {
            super::prop::check_outline(
                &format!("{pointer}/outline"),
                &self.outline,
                MAX_POLYGON_POINTS,
                cx,
            );
        }
        cx.range(
            format!("{pointer}/facing"),
            self.facing.0,
            0.0,
            360.0,
            "degrees",
        );
        let creature = matches!(
            self.who.as_slice(),
            [LifeShare {
                what: Some(LifeKind::Npc(_)) | None,
                ..
            }]
        );
        let of_one = [
            ("facing", self.facing.0 != 0.0),
            ("pose", self.pose != Pose::default()),
            ("storey", !self.storey.is_ground()),
            ("when", self.when.is_some()),
        ];
        for (field, _) in of_one.into_iter().filter(|(_, stated)| *stated) {
            if stands && creature {
                continue;
            }
            cx.error(
                format!("{pointer}/{field}"),
                "of one who stands",
                field,
                match field {
                    "when" => "Only one who stands here can be shown to some players.",
                    _ => "Only a creature that stands at a spot has this.",
                },
            );
        }
    }

    fn check_ground(&self, pointer: &str, by: Option<&dyn LaidBy>, cx: &mut RowCheck) {
        let at = format!("{pointer}/lives_on");
        let lived: Vec<TerrainId> = (self.lives_on.iter())
            .filter_map(|ground| match ground {
                LifeGround::Terrain(terrain) => Some(*terrain),
                LifeGround::Liquid(_) => None,
            })
            .collect();
        let mixed = !lived.is_empty() && lived.len() != self.lives_on.len();
        if mixed || self.on_water && !self.lives_on.is_empty() {
            cx.error(
                &at,
                "lives on ground and water",
                "both",
                "Ground or water, not both.",
            );
        }
        if !lived.is_empty()
            && let Some(terrains) = by.and_then(LaidBy::terrains)
            && !lived.iter().any(|terrain| terrains.contains(terrain))
        {
            cx.error(
                &at,
                "lives on terrains the area doesn't paint",
                format!("{} terrains", lived.len()),
                "This area paints none of these.",
            );
        }
        if self.afloat() {
            for (share, _) in
                (self.shares()).filter(|(_, share)| matches!(share.what, Some(LifeKind::Npc(_))))
            {
                cx.error(
                    format!("{pointer}{share}/what"),
                    "walks on liquid",
                    "a creature on liquid",
                    "Creatures walk the ground. Only what is harvested can lie on water.",
                );
            }
        }
    }

    fn check_who(&self, at: &str, who: &[LifeShare], cx: &mut RowCheck) {
        if who.is_empty() {
            cx.gap(at, "nobody", WHO_LIVES);
        }
        if self.at.is_some() && who.len() > 1 {
            cx.error(
                at,
                "several at one spot",
                format!("{} kinds", who.len()),
                "Only one can stand here.",
            );
        }
        for (index, share) in who.iter().enumerate() {
            cx.at_least(format!("{at}/{index}/share"), share.share, 1, "shares");
            if share.what.is_none() {
                cx.gap(format!("{at}/{index}/what"), "nobody", WHO_LIVES);
            } else if who[..index].iter().any(|other| other.what == share.what) {
                cx.error(
                    format!("{at}/{index}"),
                    "listed twice",
                    "the same thing on two lines",
                    "Listed twice. Give it one share.",
                );
            }
            if self.at.is_some()
                && share.when.is_some()
                && matches!(share.what, Some(LifeKind::Npc(_)))
            {
                cx.error(
                    format!("{at}/{index}/when"),
                    "one with a share's sky",
                    "a condition on the share of one who stands",
                    "One who stands says when by itself, beside where.",
                );
            }
        }
    }

    /// Holds the triggers of its script to the `rounds` it has: one of a round that never comes
    /// begins nothing.
    fn check_rounds_named(&self, pointer: &str, rounds: usize, cx: &mut RowCheck) {
        for (key, node) in self.script.iter().flat_map(|script| &script.nodes) {
            let NodeDoes::Trigger(trigger) = &node.does else {
                continue;
            };
            let named = round_named(trigger);
            if let Some(round) = named.filter(|round| !(1..=rounds).contains(&(*round as usize))) {
                let key = locate::escape(&key.0);
                cx.error(
                    format!("{pointer}/script/nodes/{key}/{}/round", trigger.name()),
                    "no such round",
                    round,
                    format!("Its rounds are counted from 1 to {rounds}."),
                );
            }
        }
    }

    fn check_waves(&self, pointer: &str, waves: &LifeWaves, cx: &mut RowCheck) {
        if !self.who.is_empty() {
            cx.error(
                format!("{pointer}/who"),
                "said by the rounds",
                "somebody beside rounds",
                "Each round says who it brings.",
            );
        }
        if waves.waits && self.name.is_none() {
            cx.gap(
                format!("{pointer}/name"),
                "a life nothing can wake",
                "a name the area's steps wake it by",
            );
        }
        let at = format!("{pointer}/waves");
        cx.at_least(format!("{at}/pause"), waves.pause.0, 0.0, "seconds");
        cx.at_least(format!("{at}/rounds"), waves.rounds.len(), 1, "rounds");
        self.check_rounds_named(pointer, waves.rounds.len(), cx);
        for (index, round) in waves.rounds.iter().enumerate() {
            let at = format!("{at}/rounds/{index}");
            self.check_who(&format!("{at}/who"), &round.who, cx);
            if let Some(count) = round.count.of() {
                cx.at_least(format!("{at}/count"), count, 1, "in all");
            }
            match (round.at_once, round.count.of()) {
                (None, None) => cx.gap(
                    format!("{at}/at_once"),
                    "an endless round",
                    "how many are there at a time",
                ),
                (Some(at_once), count) => {
                    cx.at_least(format!("{at}/at_once"), at_once, 1, "at a time");
                    if count.is_some_and(|count| at_once > count) {
                        cx.error(
                            format!("{at}/at_once"),
                            "more at once than in all",
                            at_once,
                            "At once can't be more than there are.",
                        );
                    }
                    if count.is_some_and(|count| count > at_once)
                        && self.respawn == ComesBack::Never
                    {
                        cx.error(
                            format!("{pointer}/respawn"),
                            "never fills a round",
                            "null, and a round of more than stand at once",
                            "A fallen one's place must fill again. Set Comes back after.",
                        );
                    }
                }
                (None, Some(_)) => {}
            }
        }
    }
}

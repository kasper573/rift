use bevy_app::App;
use bevy_ecs::entity::{EntityMapper, MapEntities};
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use strum::VariantArray;

use crate::core::chunk::{CHUNK_SIDE, ChunkIndex};
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    BuiltOfRows, Content, GameText, ImageRef, Loading, RowCheck, SchemaMark, laid_as_value,
    pieces_of,
};
use crate::core::par;
use crate::core::tick::{Cached, Planner};
use crate::core::units::{MeterPos, Meters};
use crate::systems::area::AreaTag;
use crate::systems::crafting::RecipeBookDef;
use crate::systems::interact::{self, Interactive};
use crate::systems::interface::slots::{self, InterfaceSettings, Slots};
use crate::systems::messages::{Messages, messages};
use crate::systems::movement::Position;
use crate::systems::player::Players;
use crate::systems::shop::ShopDef;
use crate::systems::{stat, visibility};

const REFRESH_ROUNDS: u32 = 3;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate_private::<Attention>()
        .replicate::<StatusBadges>();
}

/// The pixels of every mark's picture: enough to stay sharp at the largest plate on a 4K screen.
/// Marks are drawn from mipmaps, so they shrink cleanly too.
pub const MARK_PICTURE_SIZE: (u32, u32) = (128, 128);

/// A mark of the game's own, for over the heads of those with something to offer.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub struct MarkPicture {
    /// The picture of the mark, 128 × 128 pixels.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub picture: ImageRef,
    /// What the mark tells, as a player hovering it reads: "Innkeeper".
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
}

/// The marks the engine itself puts over a head, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum AttentionMark {
    QuestReady,
    QuestOffered,
    RepeatableReady,
    RepeatableOffered,
    QuestInProgress,
    QuestLocked,
    News,
    Talking,
}

messages! {
    /// What a player hovering a mark over somebody's head reads.
    pub struct MarkMessages {
        /// What the mark tells over whoever a finished quest is handed in to.
        quest_ready,
        /// What the mark tells over whoever has a quest to give.
        quest_offered,
        /// What the mark tells over whoever a finished quest that comes back is handed in to.
        repeatable_ready,
        /// What the mark tells over whoever has a quest to give that comes back.
        repeatable_offered,
        /// What the mark tells over whoever a quest still under way ends at.
        quest_in_progress,
        /// What the mark tells over whoever has a quest the character can't take yet.
        quest_locked,
        /// What the mark tells over whoever has something to say the player hasn't heard.
        news,
        /// What the mark tells over a character who is talking to somebody.
        talking,
    }
}

/// One of the marks this game puts over heads: its place among [`Marks`], the most pressing first.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct AttentionId(u32);

impl AttentionId {
    pub fn get(self, content: &Content) -> &ShownMark {
        content.built::<Marks>().0[self.0 as usize]
            .as_ref()
            .expect("a mark is only named where the game has it")
    }

    /// What tells the mark from the game's others: the word its files name it by, or the name of
    /// one only its owner holds.
    pub fn told(self, content: &Content) -> &str {
        let mark = self.get(content);
        mark.word.as_ref().unwrap_or(&mark.name)
    }
}

/// A mark as it is shown: its picture, and what a player hovering it reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownMark {
    /// What the game's files name it by, where it is a slot's or one of the game's own marks.
    pub word: Option<String>,
    pub picture: ImageRef,
    pub name: String,
}

/// Every mark of the game: the engine's slots in their order, then the game's own and those a shop
/// or a recipe book brings.
pub struct Marks(Vec<Option<ShownMark>>);

impl BuiltOfRows for Marks {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(self.0.iter().enumerate())
    }
}

impl Marks {
    /// The mark the game's files name `word`.
    pub fn named(&self, word: &str) -> Option<AttentionId> {
        self.place(|mark| mark.word.as_deref() == Some(word))
    }

    /// The mark of `picture` and its name.
    pub fn of(&self, mark: &MarkPicture) -> Option<AttentionId> {
        self.place(|shown| shown.picture == mark.picture && *shown.name == *mark.name)
    }

    /// The words the game's files may name a mark by.
    pub fn words(&self) -> impl Iterator<Item = &String> {
        self.0
            .iter()
            .flatten()
            .filter_map(|mark| mark.word.as_ref())
    }

    fn place(&self, is: impl Fn(&ShownMark) -> bool) -> Option<AttentionId> {
        self.0
            .iter()
            .position(|mark| mark.as_ref().is_some_and(&is))
            .map(|place| AttentionId(place as u32))
    }
}

impl AttentionMark {
    /// The mark that fills the slot. Only a game checked for being whole has them all.
    pub fn id(self) -> AttentionId {
        AttentionId(self as u32)
    }

    pub fn picture(self, content: &Content) -> &ImageRef {
        slots::of(content).marks.filled("marks", self)
    }

    fn name(self, words: &MarkMessages) -> &str {
        match self {
            AttentionMark::QuestReady => words.quest_ready(),
            AttentionMark::QuestOffered => words.quest_offered(),
            AttentionMark::RepeatableReady => words.repeatable_ready(),
            AttentionMark::RepeatableOffered => words.repeatable_offered(),
            AttentionMark::QuestInProgress => words.quest_in_progress(),
            AttentionMark::QuestLocked => words.quest_locked(),
            AttentionMark::News => words.news(),
            AttentionMark::Talking => words.talking(),
        }
    }
}

/// Lists every mark of the game.
pub fn list(loading: &mut Loading) {
    let content = loading.content();
    let Some(interface) = slots::try_of(&content) else {
        return;
    };
    let words = content.try_built::<Messages>();
    let mut marks: Vec<Option<ShownMark>> = AttentionMark::VARIANTS
        .iter()
        .map(|&slot| {
            let word: &str = slot.into();
            Some(ShownMark {
                word: Some(word.to_owned()),
                picture: interface.marks.get(slot)?.clone(),
                name: slot.name(&words?.marks).to_owned(),
            })
        })
        .collect();
    let mut others: Vec<ShownMark> = interface
        .own_marks
        .iter()
        .map(|(word, mark)| ShownMark {
            word: Some(word.clone()),
            picture: mark.picture.clone(),
            name: mark.name.to_string(),
        })
        .collect();
    let shops = content.table::<ShopDef>().rows().map(|shop| &shop.mark);
    let books = content
        .table::<RecipeBookDef>()
        .rows()
        .map(|book| &book.mark);
    for mark in shops.chain(books) {
        let known = marks.iter().flatten().chain(&others);
        if !known
            .into_iter()
            .any(|shown| shown.picture == mark.picture && *shown.name == *mark.name)
        {
            others.push(ShownMark {
                word: None,
                picture: mark.picture.clone(),
                name: mark.name.to_string(),
            });
        }
    }
    others.sort_by(|a, b| (a.picture.as_str(), &a.name).cmp(&(b.picture.as_str(), &b.name)));
    marks.extend(others.into_iter().map(Some));
    loading.built(Marks(marks));
}

/// Refuses a mark of another size than marks are drawn at, and one of the game's own that takes the
/// word of a slot.
pub fn check_marks(content: &Content, interface: &InterfaceSettings, check: &mut RowCheck) {
    for &slot in AttentionMark::VARIANTS {
        let word: &str = slot.into();
        if let Some(picture) = interface.marks.get(slot) {
            check_picture(content, picture, format!("/interface/marks/{word}"), check);
        }
        if interface.own_marks.contains_key(word) {
            check.error(
                format!("/interface/own_marks/{word}"),
                "mark named twice",
                format!("{word} is a mark of the game's already"),
                "a word none of the marks above has",
            );
        }
    }
    for (word, mark) in &interface.own_marks {
        mark.check(content, &format!("/interface/own_marks/{word}"), check);
    }
}

impl MarkPicture {
    /// Refuses a mark that can't be drawn or read.
    pub fn check(&self, content: &Content, pointer: &str, check: &mut RowCheck) {
        check_picture(content, &self.picture, format!("{pointer}/picture"), check);
        if self.name.trim().is_empty() {
            check.gap(format!("{pointer}/name"), "no name", "what the mark tells");
        }
    }
}

fn check_picture(content: &Content, picture: &ImageRef, pointer: String, check: &mut RowCheck) {
    let sizes = content.built::<ImageSizes>();
    if let Some(&size) = sizes.0.get(picture.as_str())
        && size != MARK_PICTURE_SIZE
    {
        check.error(
            pointer,
            "wrong size",
            format!("{} × {} pixels", size.0, size.1),
            format!("{} × {} pixels", MARK_PICTURE_SIZE.0, MARK_PICTURE_SIZE.1),
        );
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MarkedTarget {
    pub target: Entity,
    pub marks: Vec<AttentionId>,
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[component(map_entities)]
pub struct Attention(pub Vec<MarkedTarget>);

impl MapEntities for Attention {
    fn map_entities<E: EntityMapper>(&mut self, mapper: &mut E) {
        for marked in &mut self.0 {
            marked.target = mapper.get_mapped(marked.target);
        }
    }
}

impl Attention {
    pub fn of(&self, target: Entity) -> &[AttentionId] {
        self.0
            .iter()
            .find(|marked| marked.target == target)
            .map_or(&[], |marked| marked.marks.as_slice())
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct StatusBadges(pub Vec<AttentionId>);

/// Every mark `actor` wears for `viewer`, most pressing first: the badges of its status, or else
/// the engine's marks in the order of their slots, then the marks of what the actor offers.
pub fn plate_marks(world: &World, viewer: Option<Entity>, actor: Entity) -> Vec<AttentionId> {
    if let Some(badges) = world.get::<StatusBadges>(actor) {
        return badges.0.clone();
    }
    viewer
        .and_then(|viewer| world.get::<Attention>(viewer))
        .map(|attention| attention.of(actor).to_vec())
        .unwrap_or_default()
}

pub type MarkSource = fn(&World, Entity, &[Entity], &mut dyn FnMut(Entity, AttentionId));

pub type BadgeSource = fn(&World, Entity) -> Option<AttentionId>;

#[derive(Resource, Default)]
pub struct MarkSources(Vec<MarkSource>);

#[derive(Resource, Default)]
pub struct BadgeSources(Vec<BadgeSource>);

pub fn mark_source(world: &mut World, source: MarkSource) {
    world.resource_mut::<MarkSources>().0.push(source);
}

pub fn badge_source(world: &mut World, source: BadgeSource) {
    world.resource_mut::<BadgeSources>().0.push(source);
}

/// Marks what draws each player's attention and badges their status, a share of the players a
/// replication tick: what each is shown is worked out on every core from the world as the tick
/// found it, then set in the order the players were found.
#[derive(Default)]
pub struct MarkAttention {
    targets: Cached<(Entity, &'static AreaTag, &'static Position), With<Interactive>>,
    turn: u32,
    found: Vec<(Entity, Entity, AttentionId)>,
    changed: Vec<(Entity, Option<Attention>, Option<StatusBadges>)>,
}

impl Planner for MarkAttention {
    fn prepare(&mut self, world: &mut World) {
        self.targets.ready(world);
    }

    fn plan(&mut self, world: &World) {
        self.changed.clear();
        if !crate::systems::replication_tick(world) {
            return;
        }
        self.turn = (self.turn + 1) % REFRESH_ROUNDS;
        let turn = self.turn;
        let marking = &world.resource::<MarkSources>().0;
        let badging = &world.resource::<BadgeSources>().0;
        let mut players: Vec<Entity> = world
            .resource::<Players>()
            .0
            .values()
            .copied()
            .enumerate()
            .filter(|(index, _)| *index as u32 % REFRESH_ROUNDS == turn)
            .map(|(_, player)| player)
            .collect();
        players.sort_unstable();
        let sight = visibility::sight(world);
        let targets = self.targets.query(world);
        let chunks = world.resource::<ChunkIndex>();
        let mut seen: Vec<(Entity, Entity)> = players
            .par_iter()
            .with_min_len(par::grain(world, players.len()))
            .flat_map_iter(|&player| {
                let standing = world
                    .get::<AreaTag>(player)
                    .zip(world.get::<Position>(player))
                    .map(|(tag, position)| (tag.area, position.pos));
                // The chunks are as of the last filing, a tick ago: a chunk of margin covers
                // whoever walked over a chunk's edge since.
                standing
                    .into_iter()
                    .flat_map(|(area, at)| {
                        chunks
                            .around(at, Meters(sight.0 + CHUNK_SIDE.0))
                            .filter(move |&target| {
                                targets.get(target).is_ok_and(|(_, tag, standing)| {
                                    tag.area == area && standing.pos.distance(at) <= sight
                                })
                            })
                    })
                    .filter(|&target| {
                        interact::interaction_of(world, target).is_some()
                            && !stat::is_dead(world, target)
                            && visibility::present(world, target, player)
                    })
                    .map(|target| (target, player))
                    .collect::<Vec<_>>()
                    .into_iter()
            })
            .collect();
        seen.sort_unstable();
        let found = &mut self.found;
        found.clear();
        found.par_extend(
            seen.par_chunk_by(|a, b| a.0 == b.0)
                .flat_map_iter(|viewed| {
                    let target = viewed[0].0;
                    let viewers: Vec<Entity> = viewed.iter().map(|&(_, player)| player).collect();
                    let mut marks = Vec::new();
                    for source in marking {
                        source(world, target, &viewers, &mut |player, mark| {
                            marks.push((player, target, mark));
                        });
                    }
                    marks.into_iter()
                }),
        );
        found.sort_unstable();
        found.dedup();
        let found = &self.found;
        self.changed = players
            .par_iter()
            .with_min_len(par::grain(world, players.len()))
            .map(|&player| {
                let mut attention = Attention::default();
                let from = found.partition_point(|&(marked, ..)| marked < player);
                for &(_, target, mark) in found[from..]
                    .iter()
                    .take_while(|&&(marked, ..)| marked == player)
                {
                    match attention.0.last_mut() {
                        Some(marked) if marked.target == target => marked.marks.push(mark),
                        _ => attention.0.push(MarkedTarget {
                            target,
                            marks: vec![mark],
                        }),
                    }
                }
                let badges = StatusBadges(
                    badging
                        .iter()
                        .filter_map(|source| source(world, player))
                        .collect(),
                );
                (
                    player,
                    (world.get::<Attention>(player) != Some(&attention)).then_some(attention),
                    (world.get::<StatusBadges>(player) != Some(&badges)).then_some(badges),
                )
            })
            .filter(|(_, attention, badges)| attention.is_some() || badges.is_some())
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (player, attention, badges) in self.changed.drain(..) {
            if let Some(attention) = attention {
                world.entity_mut(player).insert(attention);
            }
            if let Some(badges) = badges {
                world.entity_mut(player).insert(badges);
            }
        }
    }
}

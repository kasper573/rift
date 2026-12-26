use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use bevy_ecs::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use ui::egui::{Pos2, Rect, Vec2};

use crate::core::content::{Content, RowCheck, SchemaMark};
use crate::core::script::{Formula, YesNoFormula, condition};
use crate::core::text::LineText;
use crate::systems::mention::Mention;
use crate::systems::messages;
use crate::systems::requirement;
use crate::systems::skill::{Rank, SkillId};

/// How far apart two nodes must sit on the canvas, in canvas units, not to overlap.
pub const NODE_EXTENT: f32 = 56.0;

/// The name of a node within its class tree, as the row keys it.
#[derive(
    JsonSchema, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NodeKey(pub String);

/// The skills a class teaches, a node for each.
#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SkillTree(pub Vec<SkillNode>);

/// One skill of a tree: where it stands and what learning it asks for.
#[derive(Clone)]
pub struct SkillNode {
    /// What saves know the node by: the name the skill's file was made by, unless the file says
    /// otherwise.
    pub key: NodeKey,
    pub skill: SkillId,
    pub at: TreeCell,
    /// What must be learned first.
    pub after: Vec<LearnedFirst>,
    /// From which level it can be learned.
    pub level: Option<u32>,
    pub requires: Option<YesNoFormula>,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedFirst {
    /// The skill to learn, one of the same tree.
    pub skill: SkillId,
    /// The rank of it that is enough.
    #[schemars(extend("default" = 1))]
    #[serde(default = "Rank::first", skip_serializing_if = "Rank::is_first")]
    pub rank: Rank,
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillNodeRow {
    /// The skill learned here.
    skill: SkillId,
    /// The column and the row of the tree it stands at.
    at: TreeCell,
    /// The skills that must be learned before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<LearnedFirst>,
    /// The character level it can be learned from.
    #[schemars(transform = SchemaMark::Blank.with("any level"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<u32>,
    /// What else must hold for it to be learned, asked of the learner.
    #[schemars(transform = SchemaMark::Blank.with("nothing more"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(transform = SchemaMark::Condition.with(true))]
    requires: Option<YesNoFormula>,
    /// What saves know it by.
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("the name the skill's file was made by"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<NodeKey>,
}

impl Serialize for SkillNode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let made_as = self.skill.made_as();
        SkillNodeRow {
            skill: self.skill,
            at: self.at,
            after: self.after.clone(),
            level: self.level,
            requires: self.requires.clone(),
            key: Some(self.key.clone()).filter(|key| made_as.as_deref() != Some(key.as_str())),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SkillNode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<SkillNode, D::Error> {
        let row = SkillNodeRow::deserialize(deserializer)?;
        let made_as = || NodeKey(row.skill.made_as().unwrap_or_default());
        Ok(SkillNode {
            key: row.key.unwrap_or_else(made_as),
            skill: row.skill,
            at: row.at,
            after: row.after,
            level: row.level,
            requires: row.requires,
        })
    }
}

impl JsonSchema for SkillNode {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("SkillNode")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        SkillNodeRow::json_schema(generator)
    }
}

/// One thing learning a node asks for.
#[derive(Clone, Copy)]
pub enum AccessRequirement<'t> {
    Skill {
        skill: SkillId,
        /// The node of the tree that teaches it.
        node: Option<&'t NodeKey>,
        rank: Rank,
    },
    /// A level has been reached.
    Level {
        /// The level needed.
        level: u32,
    },
    /// A condition holds.
    Condition { condition: &'t Formula },
}

/// Where a node stands on the grid of its tree, as its column and its row. A fraction stands between
/// two cells.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TreeCell(pub [f32; 2]);

/// A point of the canvas a tree is drawn on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasPoint {
    /// How far right on the tree.
    pub x: f32,
    /// How far down on the tree.
    pub y: f32,
}

/// A box of the canvas a tree is drawn on: where it begins, and how wide and high it is.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CanvasRect(pub [f32; 4]);

/// An arrow of the canvas: unlocking `from` leads toward `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlockArrow<'a> {
    pub from: &'a NodeKey,
    pub to: &'a NodeKey,
    pub rank: Rank,
}

impl SkillTree {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn node(&self, key: &str) -> Option<&SkillNode> {
        self.0.iter().find(|node| node.key.as_str() == key)
    }

    pub fn node_of(&self, skill: SkillId) -> Option<&SkillNode> {
        self.0.iter().find(|node| node.skill == skill)
    }

    /// All that learning `node` asks for.
    pub fn requirements<'t>(
        &'t self,
        node: &'t SkillNode,
    ) -> impl Iterator<Item = AccessRequirement<'t>> {
        let first = node.after.iter().map(|first| AccessRequirement::Skill {
            skill: first.skill,
            node: self.node_of(first.skill).map(|node| &node.key),
            rank: first.rank,
        });
        let level = node.level.map(|level| AccessRequirement::Level { level });
        let condition = node.requires.as_deref();
        let condition = condition.map(|condition| AccessRequirement::Condition { condition });
        first.chain(level).chain(condition)
    }

    pub fn arrows(&self) -> Vec<UnlockArrow<'_>> {
        self.0
            .iter()
            .flat_map(|to| {
                to.after.iter().filter_map(|first| {
                    Some(UnlockArrow {
                        from: &self.node_of(first.skill)?.key,
                        to: &to.key,
                        rank: first.rank,
                    })
                })
            })
            .collect()
    }

    /// The canvas the nodes take up, or nothing for an empty tree.
    pub fn bounds(&self) -> Option<Rect> {
        self.0
            .iter()
            .map(|node| node.at.point().footprint())
            .reduce(|all, next| all.union(next))
    }

    /// Whether reaching `node` takes `on` first, through any chain of skills learned first.
    pub fn depends_on(&self, node: SkillId, on: SkillId) -> bool {
        let first = |skill: SkillId| {
            let node = self.node_of(skill).into_iter();
            node.flat_map(|node| node.after.iter().map(|first| first.skill))
        };
        let mut stack: Vec<SkillId> = first(node).collect();
        let mut seen = BTreeSet::new();
        while let Some(skill) = stack.pop() {
            if skill == on {
                return true;
            }
            if seen.insert(skill) {
                stack.extend(first(skill));
            }
        }
        false
    }

    /// The skills on every cycle of skills learned first.
    pub fn cycles(&self) -> BTreeSet<SkillId> {
        self.0
            .iter()
            .map(|node| node.skill)
            .filter(|skill| self.depends_on(*skill, *skill))
            .collect()
    }

    pub fn check(&self, check: &mut RowCheck) {
        let cycles = self.cycles();
        for (place, node) in self.0.iter().enumerate() {
            let before = &self.0[..place];
            if before.iter().any(|twin| twin.skill == node.skill) {
                check.error(
                    format!("/tree/{place}/skill"),
                    "skill twice",
                    &node.key,
                    "each skill in one node of the tree",
                );
            } else if before.iter().any(|twin| twin.key == node.key) {
                check.error(
                    format!("/tree/{place}/key"),
                    "key twice",
                    &node.key,
                    "a name of its own for each node, as saves know it by",
                );
            }
            let overlapped = |twin: &&SkillNode| twin.at.point().overlaps(node.at.point());
            if let Some(other) = before.iter().find(overlapped) {
                check.error(
                    format!("/tree/{place}/at"),
                    "nodes overlap",
                    format!("{} over {}", node.key, other.key),
                    format!("nodes at least {NODE_EXTENT} apart"),
                );
            }
            for (index, first) in node.after.iter().enumerate() {
                let at = format!("/tree/{place}/after/{index}/skill");
                if first.skill == node.skill {
                    check.error(at, "needs itself", &node.key, "another node of the tree");
                } else if self.node_of(first.skill).is_none() {
                    let named = first.skill.made_as().unwrap_or_default();
                    check.error(at, "not in this tree", named, "a skill this tree teaches");
                } else if cycles.contains(&node.skill) && cycles.contains(&first.skill) {
                    check.error(
                        at,
                        "cycle",
                        format!("{} needs itself in the end", node.key),
                        "needs that lead somewhere",
                    );
                }
            }
        }
    }
}

impl TreeCell {
    /// How far apart two cells side by side, and one above the other, are drawn.
    const APART: [f32; 2] = [160.0, 140.0];
    /// Where the row of the first cell is drawn.
    const TOP: f32 = 60.0;

    pub fn point(self) -> CanvasPoint {
        let TreeCell([column, row]) = self;
        CanvasPoint {
            x: column * TreeCell::APART[0],
            y: TreeCell::TOP + row * TreeCell::APART[1],
        }
    }

    /// The cell drawn at `point`, between two where the point lies between them.
    pub fn at(point: CanvasPoint) -> TreeCell {
        TreeCell([
            point.x / TreeCell::APART[0],
            (point.y - TreeCell::TOP) / TreeCell::APART[1],
        ])
    }
}

impl CanvasPoint {
    pub fn overlaps(self, other: CanvasPoint) -> bool {
        (self.x - other.x).abs() < NODE_EXTENT && (self.y - other.y).abs() < NODE_EXTENT
    }

    pub fn footprint(self) -> Rect {
        Rect::from_center_size(Pos2::new(self.x, self.y), Vec2::splat(NODE_EXTENT * 2.0))
    }
}

impl CanvasRect {
    pub fn rect(self) -> Rect {
        let CanvasRect([x, y, width, height]) = self;
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height))
    }
}

impl CanvasRect {
    /// Where a picture of `picture` size lies to fill the box: centred, and cropped along one axis
    /// where the shapes differ.
    pub fn filled_by(self, picture: Vec2) -> Rect {
        let frame = self.rect();
        let picture = picture.max(Vec2::splat(1.0));
        let scale = (frame.width() / picture.x).max(frame.height() / picture.y);
        Rect::from_center_size(frame.center(), picture * scale)
    }

    pub fn check(self, pointer: &str, check: &mut RowCheck) {
        for (index, side) in [(2, "a width of"), (3, "a height of")] {
            check.range(
                format!("{pointer}/{index}"),
                self.0[index],
                1.0,
                8192.0,
                side,
            );
        }
    }
}

impl AccessRequirement<'_> {
    /// The one rule of access: whether someone holding `ranks` at `level` meets it, with
    /// `condition` answering for the world.
    pub fn met_by(
        &self,
        ranks: &BTreeMap<NodeKey, Rank>,
        level: u32,
        condition: impl Fn(&Formula) -> bool,
    ) -> bool {
        match self {
            AccessRequirement::Skill { node, rank, .. } => {
                node.is_some_and(|node| ranks.get(node).is_some_and(|held| held >= rank))
            }
            AccessRequirement::Level { level: needed } => level >= *needed,
            AccessRequirement::Condition { condition: wanted } => condition(wanted),
        }
    }

    /// `met_by` for an actor of the world, holding `ranks`.
    pub fn met(
        &self,
        world: &World,
        actor: Entity,
        class: &super::ClassDef,
        ranks: &BTreeMap<NodeKey, Rank>,
    ) -> bool {
        let level = class.level_at(super::xp_of(world, actor));
        let content = world.resource::<Content>();
        self.met_by(ranks, level, |condition| {
            condition::holds(world, actor, &condition::lowered(content, condition))
        })
    }

    pub fn line(&self, content: &Content) -> LineText {
        let messages = messages::of(content);
        match self {
            AccessRequirement::Skill { skill, rank, .. } => {
                let name = Mention::Skill(*skill).line(content);
                messages.condition.skill_rank_of(rank.0, name)
            }
            AccessRequirement::Level { level } => messages.condition.level_of(*level),
            AccessRequirement::Condition { condition } => {
                requirement::describe(content, messages, &condition::lowered(content, condition))
            }
        }
    }
}

impl NodeKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for NodeKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for NodeKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for NodeKey {
    fn from(key: &str) -> NodeKey {
        NodeKey(key.to_owned())
    }
}

impl From<String> for NodeKey {
    fn from(key: String) -> NodeKey {
        NodeKey(key)
    }
}

impl fmt::Display for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

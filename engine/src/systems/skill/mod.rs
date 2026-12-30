pub mod aim;
pub mod bar;
pub mod card;
pub mod client;
pub mod hotbar;
pub mod learn;
pub mod prompt;
pub mod query;
pub mod reset;
pub mod skill_type;
pub mod steps;
pub mod using;
pub mod window;

pub use hotbar::{AssignBasicAttackRequest, AssignHotbarRequest, BasicAttackPick};
pub use learn::LearnSkillsRequest;
pub use reset::{AskSkillReset, ResetAnswerRequest, ResetPrompt, ResetSkills};
pub use skill_type::{SkillSet, SkillTypeDef, SkillTypeId};
pub use using::{
    ReadyingSkill, SkillAim, SkillUseWay, UseSkill, UseSkillRequest, in_use, use_skill,
};

use crate::core::script::ReachDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Stands;
use crate::core::script::Vocabulary;
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::core::audio::playback::SfxId;
use crate::core::card::{CardFinish, CardWearer};
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, Loading, NamedContent, RowCheck, SchemaMark,
    called, serial,
};
use crate::core::content::{GameText, ImageRef, NameForms};
use crate::core::geometry::{PlacedShape, Shape, facing_from};
use crate::core::math::{ColorGradient, Pos};
use crate::core::per_rank::PerRank;
use crate::core::script::FlowCx;
use crate::core::script::behaviour::behaving;
use crate::core::script::{
    BehavingRow, Behaviour, EventKind, Facts, OwnerRow, RunnerKind, Scripts, YesNoFormula,
    condition, has_trigger, routines_read,
};
use crate::core::text::LineText;
use crate::core::time::UnixMillis;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, MeterPos, Meters, Seconds};
use crate::core::vfx::{PlayedVfx, SiteKind, VfxId};
use crate::systems::actor::model::Declared;
use crate::systems::actor::skeleton::MoveName;
use crate::systems::area::sky::SkyOver;
use crate::systems::area::{self, AreaReads, AreaTag, ReachEnd};
use crate::systems::class::{self, NodeKey, SkillPoints, SkillTree};
use crate::systems::combat::Regard;
use crate::systems::crafting::{self, RecipeKey};
use crate::systems::equipment;
use crate::systems::equipment::category::{self, EquipmentCategoryId};
use crate::systems::item::steps::WhenUsed;
use crate::systems::item::{Inventory, ItemId, ItemStack};
use crate::systems::item::{USED_POINT, USED_RANK, USED_TARGET, Used};
use crate::systems::mention::Mention;
use crate::systems::messages::{self, messages};
use crate::systems::movement;
use crate::systems::npc::{Npc, NpcDef};
use crate::systems::reach;
use crate::systems::roster::{Among, Listed, TickRoster};
use crate::systems::stat::{self, StatKind};
use crate::systems::status::Attempt;
use crate::systems::status::aspect::{Activated, Deactivated, Dealt, Interval, SkillUsed, Struck};

messages! {
    /// What the game says of skills.
    pub struct SkillMessages {
        /// What a player without a class is told learning a skill.
        learn_without_class,
        /// What a player is told putting something on a bar slot there is none of.
        no_such_slot,
        /// What a player without a skill bar is told putting something on it.
        no_hotbar,
        /// What a player without a basic attack slot is told setting their basic attack.
        no_basic_attack_slot,
        /// What a player is told aiming a skill at a spot farther off than it reaches.
        spot_too_far,
        /// What a player is told using a skill on someone out of their sight.
        cant_see,
        /// What a player is told using a skill, `{skill}`, on someone it can't land on.
        cant_target[skill: Line],
        /// What a player is told using a skill, `{skill}`, that wants a target without one.
        needs_target[skill: Line],
        /// What a player is told using an area skill, `{skill}`, without a point to aim at.
        needs_point[skill: Line],
        /// What a player is told using a spot skill, `{skill}`, without a spot to aim at.
        needs_spot[skill: Line],
        /// What a player is told using a skill, `{skill}`, that is still cooling down.
        cooling_down[skill: Line],
        /// What a player is told using a skill, `{skill}`, while lacking something it needs, `{need}`.
        needs_unmet[need: Line, skill: Line],
        /// What a player is told using a skill, `{skill}`, with too little mana, `{mana}` being what it takes.
        needs_mana[mana: Number, skill: Line],
        /// What a player is told using or placing a skill, `{skill}`, they have not learned.
        unknown_skill[skill: Line],
        /// What a player is told using a passive skill, `{skill}`.
        passive_holds[skill: Line],
        /// What a player is told placing a passive skill, `{skill}`, on the bar.
        passive_unslotted[skill: Line],
        /// What a player is told placing an item, `{item}`, they don't have on the bar.
        item_not_held[item: Line],
        /// What a player is told picking a skill, `{skill}`, that can't be a basic attack.
        not_basic_attack[skill: Line],
        /// What a player is told picking an item, `{item}`, that grants no basic attack.
        item_no_basic_attack[item: Line],
        /// The notice that a skill, `{skill}`, has become the basic attack.
        basic_attack_set[skill: Line],
        /// What a player is told planning a node, `{node}`, their tree doesn't have.
        not_in_tree(node: Text),
        /// What a player is told planning a rank of a skill, `{skill}`, they already hold at `{rank}` or above.
        already_ranked[rank: Number, skill: Line],
        /// What a player is told planning a rank, `{rank}`, past what a skill, `{skill}`, has, `{count}` being how many ranks it has.
        rank_out_of_range[count: Number, rank: Number, skill: Line],
        /// What a player is told learning more than they can pay for, `{cost}` being the points it takes and `{held}` those they can spend.
        short_of_points(cost: Number, held: Number),
        /// The notice that a skill, `{skill}`, was learned.
        learned_skill[skill: Line],
        /// The notice that a skill, `{skill}`, reached a higher rank, `{rank}`.
        learned_rank[rank: Number, skill: Line],
        /// The notice that every skill was forgotten and the points returned.
        skills_reset,
        /// What the reset confirm dialog says is given up, `{ranks}` across `{skills}`, and given back, `{points}`.
        reset_summary(points: Number, ranks: Number, skills: Number),
        /// The title of the dialog that asks whether to reset skills.
        reset_title,
        /// What the reset confirm dialog says of the bar slots.
        reset_body,
        /// The button that confirms resetting skills.
        reset_confirm,
        /// The button that declines a skill or bar change in a confirm dialog.
        keep,
        /// Why a conversation ends when its player is struck.
        under_attack,
        /// What a player is told attacking with an empty basic attack slot.
        nothing_to_attack_with,
        /// What a player is told using a skill, `{skill}`, at once with nothing under the pointer.
        nothing_to_aim_at[skill: Line],
        /// The prompt shown while aiming where to step off a mount.
        pick_shore,
        /// What the click does while aiming where a rider steps off a mount.
        step_off,
        /// What the dismiss key does while aiming where to step off a mount.
        stay_aboard,
        /// The prompt shown while aiming where to launch a mount on liquid.
        pick_liquid,
        /// What the click does while aiming where to launch a mount.
        launch,
        /// What the dismiss key does while aiming a skill at a spot.
        put_away,
        /// The prompt shown while aiming a skill at a spot.
        pick_spot,
        /// What the click does while aiming a skill at a spot.
        use_there,
        /// What marks a good spot to call a mount, `{mount}`, at.
        mount_here(mount: Text),
        /// What marks a good spot to step off at.
        step_off_here,
        /// The screen-reader name and tooltip of the grip that resizes the bar.
        reshape_bar,
        /// What the notice says while a bar slot, `{slot}`, waits for its new key, `{key}` being the key that cancels.
        rebind_prompt[key: Line, slot: Number],
        /// What a player is told pinning to a full bar.
        no_free_slot,
        /// The title of the dialog asking whether to take an entry, `{entry}`, off the bar.
        take_off_title[entry: Line],
        /// What the take-off dialog says of what remains.
        take_off_body,
        /// The button that takes an entry off the bar.
        take_off,
        /// What names an empty bar entry.
        nothing,
        /// What names an empty bar slot.
        empty,
        /// The screen-reader name of a bar slot, `{slot}` being its number and `{name}` what it holds.
        bar_slot_named(name: Text, slot: Number),
        /// What a bar slot shows while it waits for a new key.
        key_pending,
        /// The menu entry that rebinds a bar slot's key.
        rebind_key,
        /// The menu entry that empties a bar slot.
        clear_slot,
        /// What a bar slot's menu says of what it holds, `{name}`, and its key, `{key}`.
        slot_keyed[key: Line, name: Text],
        /// What a bar slot's menu says of what it holds, `{name}`, when it has no key.
        slot_unkeyed(name: Text),
        /// The screen-reader name of the basic attack slot, `{name}` being what it holds.
        basic_slot_named(name: Text),
        /// The menu entry that empties the basic attack slot.
        clear,
        /// What a bar slot shows over a skill that cools down for `{count}` more minutes.
        cooling_minutes(count: Number),
        /// What a bar slot shows over a skill that cools down for `{count}` more seconds.
        cooling_seconds(count: Number),
        /// The hint under the basic attack slot's skill card, with the keys `{interact}`, `{carry}`, `{pin}` and `{options}`.
        basic_attack_hint[carry: Line, interact: Line, options: Line, pin: Line],
        /// The hint on the empty basic attack slot, `{carry}` being the key that carries.
        basic_slot_empty_hint[carry: Line],
        /// The tooltip title of the empty basic attack slot.
        basic_slot_empty,
        /// The hint on a bar slot with a key, `{key}` being the key for its options.
        slot_options_hint[key: Line],
        /// What a bar slot's hint says when it has no key.
        slot_no_key,
        /// The hint that follows no key, `{key}` being the key for options.
        slot_bind_hint[key: Line],
        /// The hint on a bar slot that has `{key}` bound, `{usage}` being the slot input.
        slot_use_hint[key: Line, usage: Line],
        /// The hint on a bar slot, `{key}` being the key that empties it.
        slot_take_off_hint[key: Line],
        /// What the tooltip of an empty bar slot says first.
        slot_empty_hint,
        /// What the tooltip of an empty bar slot says of filling it, `{key}` being the key that carries.
        slot_fill_hint[key: Line],
        /// The tooltip title of an empty bar slot, `{slot}` being its number.
        slot_titled(slot: Number),
        /// What a player is told using an item, `{item}`, they have none of.
        item_used_up[item: Line],
        /// What a player is told binding a key, `{key}`, the game already uses for `{action}`.
        key_taken[action: Text, key: Line],
        /// What a player is told when a key, `{key}`, moves from bar slot `{lost}` to slot `{gained}`.
        key_moved[gained: Number, key: Line, lost: Number],
        /// The mark on an item's card for the skill it grants as a basic attack.
        basic_attack_mark,
        /// The band of an active skill's card.
        active_band,
        /// The band of a passive skill's card.
        passive_band,
        /// The band of the card of an active skill that has types, `{types}` being their names.
        active_band_typed(types: Text),
        /// The band of the card of a passive skill that has types, `{types}` being their names.
        passive_band_typed(types: Text),
        /// The heading of a skill card's ranks.
        heading_ranks,
        /// The heading of what a skill card's masteries make.
        heading_masters,
        /// The heading of what unlocked a learned skill.
        heading_unlocked_by,
        /// The heading of what a skill not yet learned costs.
        heading_costs,
        /// The heading of what a skill needs to be used.
        heading_to_use,
        /// What a skill card says when using the skill needs nothing.
        nothing_needed,
        /// What a skill's tooltip says of a skill not learned.
        not_learned,
        /// What a skill's tooltip says of a skill not learned that still needs `{need}`.
        not_learned_needs[need: Line],
        /// What a passive skill's tooltip says, `{tally}` being its rank and `{usage}` how it works.
        tooltip_passive(count: Number, rank: Number, usage: Text),
        /// What an active skill's tooltip says, `{tally}` being its rank and `{usage}` how it works.
        tooltip_active(count: Number, rank: Number, usage: Text),
        /// A skill's rank, `{rank}` of `{count}`.
        rank_tally(count: Number, rank: Number),
        /// What a skill's card says of a skill lent by a worn item, `{item}`.
        lent_line[item: Line],
        /// What a passive skill's card says of how it works.
        holds_while_known,
        /// How a skill that lands on one ally is described.
        target_single_ally,
        /// How a skill that lands on one enemy is described.
        target_single_enemy,
        /// How a skill that lands on allies in an area is described.
        target_area_ally,
        /// How a skill that lands on enemies in an area is described.
        target_area_enemy,
        /// How a skill that lands on allies in an area from where its user stands is described.
        target_melee_ally,
        /// How a skill that lands on enemies in an area from where its user stands is described.
        target_melee_enemy,
        /// How a skill aimed at a spot is described.
        target_spot,
        /// How a skill that lands on its user is described.
        target_user,
        /// How a circular area is described, `{radius}` being its radius in meters.
        area_circle(radius: Number),
        /// How a rectangular area is described, `{width}` by `{height}` meters.
        area_rect(height: Number, width: Number),
        /// How a cone is described, `{angle}` degrees wide and `{length}` meters long.
        area_cone(angle: Number, length: Number),
        /// How a line is described, `{length}` meters long and `{width}` wide.
        area_line(length: Number, width: Number),
        /// How far a skill reaches on its card, `{meters}` in meters.
        range_of(meters: Number),
        /// How a skill's cooldown, `{seconds}`, is described.
        cooldown_of(seconds: Number),
        /// How a skill's use time, `{seconds}`, is described.
        use_time_of(seconds: Number),
        /// How a rank is introduced on a skill card, `{rank}` being the rank and `{cost}` its cost in points.
        rank_cost(cost: Number, rank: Number),
        /// How a rank is introduced on a skill card when it changes stats: `{rank}`, its cost in points `{cost}` and `{changes}`, the list of the stats it changes.
        rank_cost_changing(rank: Number, cost: Number, changes: Text),
        /// How a skill card says a rank changes a stat: `{stat}` is `power`, `cooldown`, `range`, `radius`, `duration` or `mana`, and `{value}` the change, up or down as `{direction}` says.
        stat_change(stat: Text, value: Number, direction: Text),
        /// What a skill card says it spends, `{mana}` being the mana.
        spends_mana(mana: Number),
        /// What a skill card says it spends, `{item}`, with `{held}` how many the player holds.
        spends_item[held: Number, item: Line],
        /// What leads the row of skill types the skill window's tree is read by.
        filter_show,
        /// The choice that reads the skill window's tree by no skill type.
        filter_all,
        /// The hint of the key that raises a rank in the skill window.
        raise,
        /// The hint of the key that lowers a planned rank in the skill window.
        lower,
        /// The hint of the key that carries a skill to the bar.
        to_the_bar,
        /// The hint of the key that opens a skill's card.
        open_the_card,
        /// What the skill window says when the player has no class.
        no_class,
        /// How a locked node of the skill tree is named to a screen reader.
        state_locked,
        /// How an available node of the skill tree is named to a screen reader.
        state_available,
        /// How a learned node of the skill tree is named to a screen reader.
        state_learned,
        /// How a node of the skill tree at its last rank is named to a screen reader.
        state_maxed,
        /// How a planned node of the skill tree is named to a screen reader, `{rank}` being the planned rank.
        state_picked(rank: Number),
        /// The screen-reader name of a node of the skill tree, `{skill}` being the skill and `{state}` its state.
        node_named(skill: Text, state: Text),
        /// The screen-reader name of the skill tree.
        skill_tree,
        /// What the skill window says of the points left, `{points}`.
        points_to_spend(points: Number),
        /// What the skill window says of the points planned, `{points}`.
        points_picked(points: Number),
        /// The button that learns the planned ranks.
        learn,
        /// What the learn button's tooltip says.
        learn_tooltip,
        /// The button that drops the planned ranks.
        reset_plan,
        /// What the reset plan button's tooltip says.
        reset_plan_tooltip,
        /// The hint of the key that plans a rank on a skill's tooltip.
        hint_picks_rank,
        /// The hint of the key that takes a planned rank back on a skill's tooltip.
        hint_takes_back,
        /// The hint of the key that shows a skill's card.
        hint_shows_card,
        /// The hint of the key that puts a skill on the bar.
        hint_puts_on_bar,
        /// The hint of the key that carries a skill to a slot.
        hint_carries,
        /// The hint of the key that adds a skill to chat.
        hint_adds_to_chat,
    }
}

pub fn register(app: &mut App) {
    use bevy_replication::AppMessageExt;

    use bevy_replication::AppReplicationExt;
    app.replicate::<ReadyingSkill>()
        .replicate_private::<Learned>()
        .replicate_private::<Cooldowns>()
        .replicate_private::<Hotbar>()
        .replicate_private::<BasicAttack>()
        .replicate_private::<ResetPrompt>()
        .add_mapped_client_message::<UseSkillRequest>()
        .add_client_message::<LearnSkillsRequest>()
        .add_client_message::<AssignHotbarRequest>()
        .add_client_message::<AssignBasicAttackRequest>()
        .add_client_message::<ResetAnswerRequest>();
}

/// Every request a client may send about its skills, answered in one place.
pub fn requests(world: &mut World) {
    using::request(world);
    learn::requests(world);
    hotbar::requests(world);
    reset::answers(world);
}

pub type SkillId = ContentId<SkillDef>;

/// The time a skill's user spends readying it before it is performed. Meanwhile they stand making
/// `move` over and over, under a bar that fills. Nothing is spent until the time is up, so a skill
/// cut short before then costs nothing.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = crate::core::content::laid_as_group)]
#[serde(deny_unknown_fields)]
pub struct UseTime {
    /// How long readying it takes.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a time"))]
    #[schemars(transform = SchemaMark::Above.with(0))]
    #[schemars(transform = SchemaMark::Start.with(1.0))]
    pub seconds: Seconds,
    /// What the body does meanwhile.
    pub r#move: MoveName,
    /// Shown for as long as readying it lasts and no longer: over the ground the skill would cover
    /// when it lands on an area, else on its user.
    #[schemars(transform = SchemaMark::Blank.with("no effect"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<VfxId>,
}

behaving! {
lasts "While known";
/// Something a character does, or something that holds while it is known. A skill that does
/// nothing when it is used is passive. Its numbers may each differ by rank.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDef {
    /// The skill's name, as players see it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The picture that stands for the skill.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub icon: ImageRef,
    /// What kinds of skill it is. What stops a kind of skill stops this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Ready.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("no type"))]
    pub types: Vec<SkillTypeId>,
    /// Whom it is used on. A passive skill has no use for one.
    pub target: SkillTarget,
    /// How far away what it is aimed at may be.
    #[schemars(transform = SchemaMark::Blank.with("own range"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Within")]
    #[schemars(transform = SchemaMark::Above.with(0))]
    pub range: Option<PerRank<Meters>>,
    /// The ground a use covers. Without one, it lands on one target.
    #[schemars(transform = SchemaMark::Blank.with("one target alone"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<SkillArea>,
    /// Where the ground it covers lies.
    #[schemars(extend("default" = AreaFrom::default()))]
    #[serde(default, skip_serializing_if = "AreaFrom::is_target")]
    pub area_from: AreaFrom,
    /// The most an area lands on, the nearest first.
    #[schemars(transform = SchemaMark::Blank.with("no limit"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Most targets")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Least.with(1))]
    pub max_targets: Option<u32>,
    /// The skill points each rank costs: as many as it has ranks.
    pub points: Vec<SkillPoints>,
    /// How strong it is. Its script reads it as *power*.
    #[schemars(transform = SchemaMark::Blank.with("no power"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<PerRank<f32>>,
    /// How long what it does lasts. Its script reads it as *duration*.
    #[schemars(transform = SchemaMark::Blank.with("no duration"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(5.0))]
    pub duration: Option<PerRank<Seconds>>,
    /// The mana each use takes.
    #[schemars(transform = SchemaMark::Blank.with("0"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Least.with(0))]
    pub mana: Option<PerRank<f32>>,
    /// How long before it can be used again.
    #[schemars(transform = SchemaMark::Blank.with("0"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Least.with(0))]
    pub cooldown: Option<PerRank<Seconds>>,
    /// Sounded as its user sets about it: as its use time begins, for a skill with one.
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub sound: Option<SfxId>,
    /// The user turns to its aim and makes a move for this long before the skill is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_time: Option<UseTime>,
    /// What must hold for it to be used, asked of whoever would use it.
    #[schemars(transform = SchemaMark::Blank.with("always usable"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(title = "Available to")]
    #[schemars(transform = SchemaMark::Condition.with(true))]
    pub requires: Option<YesNoFormula>,
    /// The categories of equipment of which its user must hold or wear any one to use it.
    #[schemars(transform = SchemaMark::Blank.with("anything in hand"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub wielding: Vec<EquipmentCategoryId>,
    /// The items each use takes from the bag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses_up: Vec<ItemStack>,
    /// Whether it can be set as the attack a click on an enemy uses.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub basic_attack: bool,
    /// The recipes whoever knows the skill masters, for as long as they know it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(title = "Masters recipes")]
    pub masters: Vec<RecipeKey>,
    /// How the skill's card is dressed. It paints in the two colours of its kind of card.
    #[schemars(transform = SchemaMark::Blank.with("a plain card"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(title = "Card")]
    pub finish: Option<CardFinish>,
}
}

/// Whom a player aims a skill at.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    VariantArray,
    IntoStaticStr,
)]
#[schemars(transform = called(&[("enemy", "an enemy"), ("ally", "an ally"), ("self", "myself"), ("spot", "a spot")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SkillTarget {
    Enemy,
    /// The user's allies, and the user.
    Ally,
    #[serde(rename = "self")]
    #[strum(serialize = "self")]
    User,
    /// A point on the ground, which the user is never walked toward.
    Spot,
}

/// Where a skill's area lies.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    VariantArray,
    IntoStaticStr,
)]
#[schemars(transform = called(&[("target", "the target"), ("self", "the user")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AreaFrom {
    /// Where the user aims.
    #[default]
    Target,
    /// From where the user stands toward where they aim, as a sweep does.
    #[serde(rename = "self")]
    #[strum(serialize = "self")]
    User,
}

impl AreaFrom {
    fn is_target(&self) -> bool {
        *self == AreaFrom::Target
    }
}

/// The ground a use covers: one shape, which ranks may widen.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SkillArea {
    /// All within a distance of its middle.
    Circle {
        /// How far the area reaches from its centre.
        #[schemars(transform = SchemaMark::Start.with(3.0))]
        radius: PerRank<Meters>,
    },
    /// A box, turned the way the user faces.
    Rect {
        /// How wide the area is.
        #[schemars(transform = SchemaMark::Start.with(2.0))]
        width: Meters,
        /// How tall the area is.
        #[schemars(transform = SchemaMark::Start.with(2.0))]
        height: Meters,
    },
    /// A cone opening away from the user.
    Cone {
        /// How wide the cone opens.
        #[schemars(transform = SchemaMark::Start.with(90.0))]
        angle: Degrees,
        /// How far the cone reaches.
        #[schemars(transform = SchemaMark::Start.with(3.0))]
        length: PerRank<Meters>,
    },
    /// A strip leading away from the user.
    Line {
        /// How far the line reaches.
        #[schemars(transform = SchemaMark::Start.with(5.0))]
        length: PerRank<Meters>,
        /// How wide the line is.
        #[schemars(extend("default" = 1.0))]
        #[serde(default = "a_metre", skip_serializing_if = "is_a_metre")]
        width: Meters,
    },
}

impl SkillArea {
    /// The shape it is at the rank `rank`.
    pub fn at(&self, rank: Rank) -> Option<Shape> {
        let rank = usize::from(rank.0);
        Some(match self {
            SkillArea::Circle { radius } => Shape::Circle {
                radius: radius.at(rank)?,
            },
            SkillArea::Rect { width, height } => Shape::Rect {
                width: *width,
                height: *height,
            },
            SkillArea::Cone { angle, length } => Shape::Cone {
                angle: *angle,
                length: length.at(rank)?,
            },
            SkillArea::Line { length, width } => Shape::Line {
                length: length.at(rank)?,
                width: *width,
            },
        })
    }

    /// The measure ranks may widen, with the place in the area that holds it.
    pub fn widens(&self) -> Option<(&'static str, &PerRank<Meters>)> {
        match self {
            SkillArea::Circle { radius } => Some(("/circle/radius", radius)),
            SkillArea::Cone { length, .. } => Some(("/cone/length", length)),
            SkillArea::Line { length, .. } => Some(("/line/length", length)),
            SkillArea::Rect { .. } => None,
        }
    }
}

fn a_metre() -> Meters {
    Meters(1.0)
}

fn is_a_metre(width: &Meters) -> bool {
    *width == a_metre()
}

impl ContentFile for SkillDef {
    const TABLE: &'static str = "skill";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        check.count("/points", self.points.len(), 1, 20, "ranks");
        for (pointer, stat) in self.numbers() {
            if let Some(told) = stat.told_apart()
                && told != self.points.len()
            {
                check.error(
                    pointer,
                    "ranks don't match",
                    told,
                    format!(
                        "one number, or as many as points has: {}",
                        self.points.len()
                    ),
                );
            }
        }
        for (pointer, stat) in [
            (
                "/cooldown",
                &self.cooldown.as_ref().map(|at| at.map(|at| at.0)),
            ),
            ("/mana", &self.mana),
        ] {
            let least = stat.iter().flat_map(PerRank::numbers);
            if let Some(below) = least.copied().find(|number| *number < 0.0) {
                check.error(pointer, "out of range", below, "0 or more");
            }
        }
        if let Some(time) = &self.use_time
            && time.seconds.0 <= 0.0
        {
            check.error(
                "/use_time/seconds",
                "out of range",
                time.seconds.0,
                "more than 0 s",
            );
        }
        let ranges = self.range.iter().flat_map(PerRank::numbers);
        if let Some(range) = ranges.copied().find(|range| range.0 <= 0.0) {
            check.error("/range", "out of range", range.0, "more than 0 m");
        }
        if let Some(most) = self.max_targets {
            check.at_least("/max_targets", most, 1, "targets");
        }
        for (index, stack) in self.uses_up.iter().enumerate() {
            check.at_least(format!("/uses_up/{index}/count"), stack.count, 1, "items");
        }
        if self.basic_attack {
            let answers = "nothing: a basic attack is used again and again";
            for (pointer, rule, has) in [
                (
                    "/uses_up",
                    "basic attack that uses items up",
                    !self.uses_up.is_empty(),
                ),
                ("/mana", "basic attack that takes mana", self.takes_mana()),
                ("/cooldown", "basic attack with a cooldown", self.cools()),
            ] {
                if has {
                    check.error(pointer, rule, &self.name, answers);
                }
            }
        }
    }
}

impl NamedContent for SkillDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl BehavingRow for SkillDef {
    const OWNER: RunnerKind = SKILL_RUNNER;

    fn behaviour(&self) -> Behaviour {
        SkillDef::behaviour(self)
    }

    fn facts(&self, content: &Content, id: SkillId) -> Facts {
        Facts::default().with(id.targeting(content))
    }
}

impl Targeting {
    /// Whether a use lands on one alone, who may be its user.
    /// That of a skill used on `target`, which covers an area or lands on one alone.
    pub fn of(target: SkillTarget, covers_area: bool, area_from: AreaFrom) -> Targeting {
        let affects = match target {
            SkillTarget::Enemy => Affects::Enemy,
            SkillTarget::Ally => Affects::Ally,
            SkillTarget::Spot => return Targeting::Spot,
            SkillTarget::User => return Targeting::User,
        };
        match area_from {
            _ if !covers_area => Targeting::Single { affects },
            AreaFrom::Target => Targeting::RangedArea { affects },
            AreaFrom::User => Targeting::MeleeArea { affects },
        }
    }

    pub fn is_on_one(&self) -> bool {
        matches!(self, Targeting::User | Targeting::Single { .. })
    }
}

/// How a skill is aimed, and so whether its user walks before using it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, IntoStaticStr)]
#[serde(tag = "type", rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Targeting {
    /// The actor using it themselves.
    User,
    /// A single actor it affects, walked into range of.
    Single { affects: Affects },
    /// A shape centred on a point, walked into range of.
    RangedArea { affects: Affects },
    /// A shape from where the user stands, toward the point aimed at, which is never walked
    /// toward: however far off, it only says which way the user turns.
    MeleeArea { affects: Affects },
    /// A spot within range of where the user stands, which they are never walked toward:
    /// nothing is hit there, and what comes of it is for the skill's steps to say.
    Spot,
}

/// Whom a skill lands on, by how its user regards them.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Affects {
    /// The user's allies, and the user.
    Ally,
    Enemy,
}

impl From<Affects> for Regard {
    fn from(affects: Affects) -> Regard {
        match affects {
            Affects::Ally => Regard::Ally,
            Affects::Enemy => Regard::Enemy,
        }
    }
}

impl Targeting {
    pub fn affects(self) -> Option<Affects> {
        match self {
            Targeting::Single { affects, .. }
            | Targeting::RangedArea { affects, .. }
            | Targeting::MeleeArea { affects, .. } => Some(affects),
            Targeting::User | Targeting::Spot => None,
        }
    }

    /// Whether it is aimed no farther from the user than the skill's range.
    pub fn in_range(self) -> bool {
        match self {
            Targeting::Single { .. } | Targeting::RangedArea { .. } | Targeting::Spot => true,
            Targeting::User | Targeting::MeleeArea { .. } => false,
        }
    }

    /// Whether the user walks until what it is aimed at is in range.
    pub fn walks(self) -> bool {
        matches!(
            self,
            Targeting::Single { .. } | Targeting::RangedArea { .. }
        )
    }

    /// Whether it lands on ground rather than on one actor.
    pub fn on_ground(self) -> bool {
        matches!(
            self,
            Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }
        )
    }

    pub fn aimed_at_point(self) -> bool {
        matches!(
            self,
            Targeting::RangedArea { .. } | Targeting::MeleeArea { .. } | Targeting::Spot
        )
    }

    pub fn hostile(self) -> bool {
        self.affects() == Some(Affects::Enemy)
    }

    /// Where a use toward `point` by a user standing at `from` lays the shape down.
    pub fn place(self, shape: Shape, from: Pos<Meters>, point: Pos<Meters>) -> PlacedShape {
        let facing = facing_from(from, point);
        match self {
            Targeting::MeleeArea { .. } => PlacedShape::from_start(shape, from, facing),
            _ => PlacedShape::centred(shape, point, facing),
        }
    }

    /// What those a use lands on are counted nearest to, for a use toward `point` by a user
    /// standing at `from`.
    pub fn anchor(self, from: Pos<Meters>, point: Pos<Meters>) -> Pos<Meters> {
        match self {
            Targeting::MeleeArea { .. } => from,
            _ => point,
        }
    }

    pub fn label(self) -> &'static str {
        self.into()
    }

    pub fn named(self, words: &SkillMessages) -> &str {
        match self {
            Targeting::Single {
                affects: Affects::Ally,
            } => words.target_single_ally(),
            Targeting::Single {
                affects: Affects::Enemy,
            } => words.target_single_enemy(),
            Targeting::RangedArea {
                affects: Affects::Ally,
            } => words.target_area_ally(),
            Targeting::RangedArea {
                affects: Affects::Enemy,
            } => words.target_area_enemy(),
            Targeting::MeleeArea {
                affects: Affects::Ally,
            } => words.target_melee_ally(),
            Targeting::MeleeArea {
                affects: Affects::Enemy,
            } => words.target_melee_enemy(),
            Targeting::Spot => words.target_spot(),
            Targeting::User => words.target_user(),
        }
    }
}

/// The numbers of a skill that may differ by rank.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    VariantArray,
    IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "title_case")]
pub enum SkillStat {
    Power,
    Cooldown,
    Range,
    Radius,
    Duration,
    /// How much mana a use takes.
    Mana,
}

impl SkillStat {
    /// What `def` tells of the number as its rank goes from the one before `rank` to it, to three
    /// decimals. What a use says of itself, how far, how wide and how often, tells nothing at the
    /// first rank.
    pub fn change_at(self, def: &SkillDef, rank: Rank) -> f32 {
        let said_by_use = matches!(
            self,
            SkillStat::Cooldown | SkillStat::Range | SkillStat::Radius
        );
        if rank <= Rank::FIRST && said_by_use {
            return 0.0;
        }
        let before = def.stat(Rank(rank.0.saturating_sub(1)), self);
        ((def.stat(rank, self) - before) * 1000.0).round() / 1000.0
    }

    pub fn key(self) -> &'static str {
        match self {
            SkillStat::Power => "power",
            SkillStat::Cooldown => "cooldown",
            SkillStat::Range => "range",
            SkillStat::Radius => "radius",
            SkillStat::Duration => "duration",
            SkillStat::Mana => "mana",
        }
    }
}

/// How far into a skill's ranks someone is: `NONE` outside them, `FIRST` at the first.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
)]
#[serde(transparent)]
pub struct Rank(pub u8);

impl Rank {
    pub const NONE: Rank = Rank(0);
    pub const FIRST: Rank = Rank(1);

    pub fn first() -> Rank {
        Rank::FIRST
    }

    pub fn is_first(&self) -> bool {
        *self == Rank::FIRST
    }
}

/// The ranks a character learned in its class tree, by node.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Learned(pub BTreeMap<NodeKey, Rank>);

impl Learned {
    pub fn rank<K: Ord + ?Sized>(&self, node: &K) -> Rank
    where
        NodeKey: Borrow<K>,
    {
        self.0.get(node).copied().unwrap_or(Rank::NONE)
    }

    /// The skills the learned nodes stand for, at their ranks.
    pub fn skills<'a>(&'a self, tree: &'a SkillTree) -> impl Iterator<Item = (SkillId, Rank)> + 'a {
        self.0.iter().filter_map(|(key, rank)| {
            let node = tree.node(key.as_str())?;
            (*rank > Rank::NONE).then_some((node.skill, *rank))
        })
    }

    pub fn cost(&self, content: &Content, tree: &SkillTree) -> SkillPoints {
        self.skills(tree)
            .fold(SkillPoints(0), |sum, (skill, rank)| {
                sum + skill.get(content).cost_to(rank)
            })
    }

    pub fn ranks(&self) -> u32 {
        self.0.values().map(|rank| u32::from(rank.0)).sum()
    }

    pub fn skills_held(&self) -> u32 {
        self.0.values().filter(|rank| **rank > Rank::NONE).count() as u32
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Cooldowns(pub BTreeMap<SkillId, UnixMillis>);

impl Cooldowns {
    pub fn ready_at(&self, skill: SkillId) -> Option<UnixMillis> {
        self.0.get(&skill).copied()
    }

    pub fn cooling(&self, skill: SkillId, now: UnixMillis) -> bool {
        self.ready_at(skill).is_some_and(|ready| ready > now)
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Hotbar(pub Vec<HotbarEntry>);

/// A place on the bar, counted from zero; the player sees it numbered from one.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(transparent)]
pub struct HotbarSlot(pub u32);

impl HotbarSlot {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn number(self) -> u32 {
        self.0 + 1
    }

    /// The first `count` slots, in order.
    pub fn first(count: u32) -> impl Iterator<Item = HotbarSlot> {
        (0..count).map(HotbarSlot)
    }
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HotbarEntry {
    #[default]
    Empty,
    /// A skill, used from the hotbar.
    Skill(SkillId),
    /// An item, used from the hotbar.
    Item(ItemId),
}

impl Hotbar {
    pub fn entry(&self, slot: HotbarSlot) -> HotbarEntry {
        self.0.get(slot.index()).copied().unwrap_or_default()
    }

    /// Puts `entry` in `slot`, taking it out of any other slot: the bar holds each skill or item
    /// once, so slotting it again moves it.
    pub fn set(&mut self, slot: HotbarSlot, entry: HotbarEntry) {
        if entry != HotbarEntry::Empty {
            for held in &mut self.0 {
                if *held == entry {
                    *held = HotbarEntry::Empty;
                }
            }
        }
        if self.0.len() <= slot.index() {
            self.0.resize(slot.index() + 1, HotbarEntry::Empty);
        }
        self.0[slot.index()] = entry;
        while self.0.last() == Some(&HotbarEntry::Empty) {
            self.0.pop();
        }
    }

    pub fn first_free(&self, within: u32) -> Option<HotbarSlot> {
        HotbarSlot::first(within).find(|slot| self.entry(*slot) == HotbarEntry::Empty)
    }

    pub fn slot_of(&self, entry: HotbarEntry) -> Option<HotbarSlot> {
        self.0
            .iter()
            .position(|held| *held == entry)
            .map(|slot| HotbarSlot(slot as u32))
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BasicAttack(pub Option<SkillId>);

impl SkillDef {
    pub fn rank_count(&self) -> u8 {
        self.points.len() as u8
    }

    /// The ranks someone may hold the skill at.
    pub fn ranks(&self) -> RangeInclusive<Rank> {
        Rank::FIRST..=Rank(self.rank_count())
    }

    pub fn each_rank(&self) -> impl Iterator<Item = Rank> + use<> {
        (Rank::FIRST.0..=self.rank_count()).map(Rank)
    }

    pub fn cost_to(&self, rank: Rank) -> SkillPoints {
        self.points
            .iter()
            .take(usize::from(rank.0))
            .fold(SkillPoints(0), |sum, cost| sum + *cost)
    }

    /// The whole of a number at `rank`: 0 where the skill states none, or outside its ranks.
    pub fn stat(&self, rank: Rank, stat: SkillStat) -> f32 {
        let at = usize::from(rank.0);
        let stated = match stat {
            SkillStat::Power => self.power.as_ref().and_then(|power| power.at(at)),
            SkillStat::Mana => self.mana.as_ref().and_then(|mana| mana.at(at)),
            SkillStat::Cooldown => Some(self.cooldown_at(rank).0),
            SkillStat::Duration => {
                let duration = self.duration.as_ref();
                duration.and_then(|duration| Some(duration.at(at)?.0))
            }
            SkillStat::Range => self.range_at(rank).map(|range| range.0 as f32),
            SkillStat::Radius => {
                let widens = self.area.as_ref().and_then(SkillArea::widens);
                widens.and_then(|(_, radius)| Some(radius.at(at)?.0 as f32))
            }
        };
        stated.unwrap_or(0.0)
    }

    /// Whether the skill states the number at all.
    pub fn states(&self, stat: SkillStat) -> bool {
        match stat {
            SkillStat::Power => self.power.is_some(),
            SkillStat::Duration => self.duration.is_some(),
            SkillStat::Mana => self.mana.is_some(),
            SkillStat::Cooldown => self.cooldown.is_some(),
            SkillStat::Range => self.range.is_some(),
            SkillStat::Radius => self.area.is_some(),
        }
    }

    pub fn cooldown_at(&self, rank: Rank) -> Seconds {
        let cooldown = self.cooldown.as_ref();
        cooldown
            .and_then(|cooldown| cooldown.at(usize::from(rank.0)))
            .unwrap_or(Seconds(0.0))
    }

    /// How much mana a use at `rank` takes.
    pub fn mana_at(&self, rank: Rank) -> f32 {
        self.stat(rank, SkillStat::Mana)
    }

    /// How far away what it is aimed at may be, where the skill says.
    pub fn range_at(&self, rank: Rank) -> Option<Meters> {
        self.range.as_ref()?.at(usize::from(rank.0))
    }

    fn takes_mana(&self) -> bool {
        let mana = self.mana.iter().flat_map(PerRank::numbers);
        mana.copied().any(|mana| mana > 0.0)
    }

    fn cools(&self) -> bool {
        let cooldown = self.cooldown.iter().flat_map(PerRank::numbers);
        cooldown.copied().any(|cooldown| cooldown.0 > 0.0)
    }

    /// Every number that may differ by rank, by its place in the skill, with only whether and how
    /// often it does.
    fn numbers(&self) -> Vec<(String, PerRank<()>)> {
        let mut numbers = Vec::new();
        let mut take = |pointer: &str, number: Option<PerRank<()>>| {
            numbers.extend(number.map(|number| (pointer.to_owned(), number)));
        };
        take("/range", self.range.as_ref().map(|it| it.map(|_| ())));
        take("/power", self.power.as_ref().map(|it| it.map(|_| ())));
        take("/duration", self.duration.as_ref().map(|it| it.map(|_| ())));
        take("/mana", self.mana.as_ref().map(|it| it.map(|_| ())));
        take("/cooldown", self.cooldown.as_ref().map(|it| it.map(|_| ())));
        if let Some((pointer, measure)) = self.area.as_ref().and_then(SkillArea::widens) {
            take(&format!("/area{pointer}"), Some(measure.map(|_| ())));
        }
        numbers
    }
}

impl SkillId {
    /// Whether it is never used, and holds for as long as it is known: nothing it does answers
    /// its use.
    pub fn is_passive(self, content: &Content) -> bool {
        let def = self.get(content);
        !has_trigger::<WhenUsed>(content, &def.script, &def.routines)
    }

    pub fn targeting(self, content: &Content) -> Targeting {
        let def = self.get(content);
        if self.is_passive(content) {
            return Targeting::User;
        }
        Targeting::of(def.target, def.area.is_some(), def.area_from)
    }

    /// The ground a use at `rank` covers, when it covers any.
    pub fn shape_at(self, content: &Content, rank: Rank) -> Option<Shape> {
        let on_ground = self.targeting(content).on_ground();
        let area = self.get(content).area.as_ref();
        area.filter(|_| on_ground)?.at(rank)
    }
}

/// The one complaint about a row holding a skill at a rank outside its ranks.
pub fn check_rank(
    check: &mut RowCheck,
    pointer: String,
    content: &Content,
    skill: SkillId,
    rank: Rank,
) {
    let def = skill.get(content);
    if !def.ranks().contains(&rank) {
        check.error(
            pointer,
            "rank out of range",
            rank.0,
            format!(
                "1 to {}, the ranks of {}",
                def.rank_count(),
                skill.path(content)
            ),
        );
    }
}

/// Every skill an actor may use now, at the rank it has it: an npc's listed skills, the ranks
/// learned in its class tree, and what its worn equipment or the usable items it carries grant at
/// rank one.
pub fn known(world: &World, actor: Entity) -> BTreeMap<SkillId, Rank> {
    let content = world.resource::<Content>();
    let tree = class::of(world, actor).map(|class| &class.get(content).tree);
    let worn = equipment::worn(world, actor);
    let carried = world
        .get::<Inventory>(actor)
        .into_iter()
        .flat_map(|bag| bag.stacks().map(|(_, stack)| stack.item));
    known_from(
        content,
        tree,
        world.get::<Learned>(actor),
        worn,
        carried,
        world.get::<Npc>(actor).map(|npc| npc.def.get(content)),
    )
}

/// `known`, from the parts a character is made of, so a snapshot is checked the way the world
/// answers for the character it becomes.
pub fn known_from(
    content: &Content,
    tree: Option<&SkillTree>,
    learned: Option<&Learned>,
    worn: impl Iterator<Item = ItemId>,
    carried: impl Iterator<Item = ItemId>,
    npc: Option<&NpcDef>,
) -> BTreeMap<SkillId, Rank> {
    let mut known = BTreeMap::new();
    if let (Some(tree), Some(learned)) = (tree, learned) {
        known.extend(learned.skills(tree));
    }
    for skill in worn.flat_map(|item| grants_of(content, item)) {
        known.entry(*skill).or_insert(Rank::FIRST);
    }
    for skill in carried.filter_map(|item| item_skill(content, item)) {
        known.entry(skill).or_insert(Rank::FIRST);
    }
    if let Some(npc) = npc {
        known.extend(npc.skills.iter().map(|listed| (listed.skill, listed.rank)));
    }
    known
}

/// Why an actor could not use the skill at all, whatever its aim or readiness.
pub fn unusable(world: &World, actor: Entity, skill: SkillId) -> Option<LineText> {
    let content = world.resource::<Content>();
    if rank_of(world, actor, skill) == Rank::NONE {
        Some(unknown(skill, content))
    } else {
        passive(world, skill)
    }
}

/// Why `skill` is never used: it is passive, and holds on its own.
pub fn passive(world: &World, skill: SkillId) -> Option<LineText> {
    let content = world.resource::<Content>();
    skill.is_passive(content).then(|| {
        messages::of(content)
            .skill
            .passive_holds(Mention::Skill(skill).line(content))
    })
}

/// Why a passive skill takes no bar slot.
pub fn unslotted(skill: SkillId, content: &Content) -> LineText {
    messages::of(content)
        .skill
        .passive_unslotted(Mention::Skill(skill).line(content))
}

/// Why a skill the actor has not learned is turned down.
pub fn unknown(skill: SkillId, content: &Content) -> LineText {
    messages::of(content)
        .skill
        .unknown_skill(Mention::Skill(skill).span(content))
}

pub fn rank_of(world: &World, actor: Entity, skill: SkillId) -> Rank {
    known(world, actor)
        .get(&skill)
        .copied()
        .unwrap_or(Rank::NONE)
}

/// The skills an actor's worn equipment grants, in slot order.
pub fn granted(world: &World, actor: Entity) -> Vec<SkillId> {
    let content = world.resource::<Content>();
    equipment::worn(world, actor)
        .flat_map(|item| grants_of(content, item).iter().copied())
        .collect()
}

pub fn grants_of(content: &Content, item: ItemId) -> &[SkillId] {
    item.get(content).grants(content)
}

/// What `actor` attempts by using `skill`, as its bans are asked: the use of an item when one
/// they carry uses it, and the skill itself otherwise.
pub fn attempt<'a>(
    world: &World,
    actor: Entity,
    skill: SkillId,
    content: &'a Content,
) -> Attempt<'a> {
    if carried_as_item(world, actor, skill) {
        Attempt::Item
    } else {
        Attempt::Skill(skill.get(content))
    }
}

/// Whether using `skill` is using an item `actor` carries: one that uses it.
pub fn carried_as_item(world: &World, actor: Entity, skill: SkillId) -> bool {
    let content = world.resource::<Content>();
    world.get::<Inventory>(actor).is_some_and(|bag| {
        bag.stacks()
            .any(|(_, stack)| item_skill(content, stack.item) == Some(skill))
    })
}

/// The skill a use of the item uses, for a usable item that uses one.
pub fn item_skill(content: &Content, item: ItemId) -> Option<SkillId> {
    item.get(content).uses_skill
}

/// The first skill flagged a basic attack among what the worn items grant, in slot order.
pub fn first_flagged_grant(
    content: &Content,
    worn: impl Iterator<Item = ItemId>,
) -> Option<SkillId> {
    worn.flat_map(|item| grants_of(content, item).iter().copied())
        .find(|skill| skill.get(content).basic_attack)
}

/// How far from where `actor` stands the skill may be aimed at `rank`, the actor's own Range where
/// the skill says none; none for a skill used where its user stands.
pub fn range_of(world: &World, actor: Entity, skill: SkillId, rank: Rank) -> Option<Meters> {
    let content = world.resource::<Content>();
    if !skill.targeting(content).in_range() {
        return None;
    }
    let own = || Meters(f64::from(stat::effective(world, actor, StatKind::Range)).max(0.0));
    let stated = skill.get(content).range_at(rank.max(Rank::FIRST));
    Some(stated.unwrap_or_else(own))
}

/// Whom a use lands on, read from the use that raised the running script: the user, the aimed
/// actor when it still stands where the skill may reach it, or the actors inside the shape, the
/// nearest its anchor first.
pub fn targets(world: &World, cx: &FlowCx, skill: SkillId) -> Vec<Entity> {
    let Some(user) = cx.subject else {
        return Vec::new();
    };
    let content = world.resource::<Content>();
    let target = skill.targeting(content);
    match target {
        Targeting::User => vec![user],
        Targeting::Spot => Vec::new(),
        Targeting::Single { .. } => used_target(world, cx)
            .filter(|who| using::fits(world, user, *who, target))
            .into_iter()
            .collect(),
        Targeting::RangedArea { .. } | Targeting::MeleeArea { .. } => {
            let Some((footprint, anchor)) = laid(world, cx, skill) else {
                return Vec::new();
            };
            let Some(roster) = world.get_resource::<TickRoster>() else {
                return Vec::new();
            };
            let Some(area) = world.get::<AreaTag>(user).map(|tag| tag.area) else {
                return Vec::new();
            };
            let mut inside: Vec<(Entity, Meters)> = roster
                .near(Among::Anyone, footprint.at, footprint.reach())
                .filter(|listed| listed.area == area && footprint.contains(listed.at))
                .filter(|listed| lands_on(world, user, &footprint, listed))
                .filter(|listed| using::fits(world, user, listed.entity, target))
                .map(|listed| (listed.entity, listed.at.distance(anchor)))
                .collect();
            inside.sort_by(|(a, da), (b, db)| da.0.total_cmp(&db.0).then(a.cmp(b)));
            let most = skill.get(content).max_targets;
            inside
                .into_iter()
                .take(most.map_or(usize::MAX, |most| most as usize))
                .map(|(entity, _)| entity)
                .collect()
        }
    }
}

/// Whether an area `user` laid as `footprint` lands on `listed`, who stands within its
/// outline: no farther from where it is laid, on its user's storey, than it reaches, a
/// storey's height counted, and along a clear line from its user.
fn lands_on(world: &World, user: Entity, footprint: &PlacedShape, listed: &Listed) -> bool {
    let (Some(from), Some(area)) = (reach::end(world, user), area::of(world, user)) else {
        return false;
    };
    if area.nothing_over_ground() {
        return true;
    }
    let laid = StoreyPos::new(footprint.at, from.at.storey);
    let there = ReachEnd {
        at: listed.stands(),
        over: movement::top_of(world, listed.entity),
    };
    let on = AreaReads::in_world(world, area);
    on.apart(laid, there.at) <= footprint.reach() && on.sees(from, there, SkyOver::of(world))
}

/// The ground a use covers, laid as its targeting lays it toward the aimed point.
pub fn footprint(world: &World, cx: &FlowCx, skill: SkillId) -> Option<PlacedShape> {
    laid(world, cx, skill).map(|(footprint, _)| footprint)
}

pub fn aimed_point(world: &World, cx: &FlowCx, skill: SkillId) -> Option<StoreyPos> {
    let user = cx.subject?;
    match skill.targeting(world.resource::<Content>()) {
        Targeting::User => movement::standing(world, user),
        Targeting::Single { .. } => movement::standing(world, used_target(world, cx)?),
        Targeting::RangedArea { .. } | Targeting::MeleeArea { .. } | Targeting::Spot => {
            cx.event.get(USED_POINT)?.as_place()
        }
    }
}

/// The ground a use covers, with the point those it lands on are counted nearest to.
fn laid(world: &World, cx: &FlowCx, skill: SkillId) -> Option<(PlacedShape, Pos<Meters>)> {
    let user = cx.subject?;
    let content = world.resource::<Content>();
    let shape = skill.shape_at(content, used_rank(cx))?;
    let targeting = skill.targeting(content);
    let from = movement::position(world, user)?;
    let point = aimed_point(world, cx, skill).map_or(from, |point| point.pos);
    Some((
        targeting.place(shape, from, point),
        targeting.anchor(from, point),
    ))
}

fn used_target(world: &World, cx: &FlowCx) -> Option<Entity> {
    let target = cx.event.get(USED_TARGET)?.as_actor()?;
    world.get_entity(target).ok().map(|entity| entity.id())
}

fn used_rank(cx: &FlowCx) -> Rank {
    cx.event
        .get(USED_RANK)
        .and_then(|rank| u8::try_from(rank.as_int()).ok())
        .map_or(Rank::FIRST, Rank)
}

/// The effects skills play while they are being used.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let skills = content.table::<SkillDef>().iter();
    let plays = skills.filter_map(|(id, def)| {
        let effect = def.use_time.as_ref()?.effect?;
        let site = if id.targeting(content).on_ground() {
            SiteKind::Area
        } else {
            SiteKind::Actor
        };
        let by = format!("{}, as its use time's effect", id.path(content));
        Some(PlayedVfx::by(&by, effect, &[site]))
    });
    plays.collect()
}

/// What a skill may state follows from what its scripts answer: an active skill answers `used` and
/// no aspect event, a passive one is never used, so nothing of a use may be stated of it but its
/// target, which goes unread. A value only the default file states is no fault of the skill's.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    for (id, def) in loading.rows::<SkillDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(finish) = &def.finish {
            let worn = CardWearer::plain(ColorGradient::BLANK);
            finish.check(&content, "/finish", worn, &mut check);
        }
        if let Some(time) = &def.use_time
            && let Some(problem) = Declared::problem(&content, &(&time.r#move).into())
        {
            check.problem("/use_time/move", problem);
        }
        for (index, mastery) in def.masters.iter().enumerate() {
            if let Some(problem) = crafting::mastery_problem(&content, mastery) {
                loading.row_error(id, &format!("/masters/{index}"), problem);
            }
        }
        if let Some(requires) = &def.requires
            && let Err(fault) = condition::check_stated(&content, requires)
        {
            check.error("/requires", fault.rule, "the condition", fault.expected);
        }
        if !def.wielding.is_empty() && category::of_any(&content, &def.wielding).next().is_none() {
            let wielded = "an item to wield for it, or it can't be used";
            let none = ContentProblem::new("nothing to wield", "no item of its kinds", wielded);
            check.problem("/wielding", none.flaw());
        }
        if !routines_read(&content, &def.routines) {
            loading.row_errors(id, check);
            continue;
        }
        let says = |pointer: &str, stated: bool| stated && loading.says(&content, id, pointer);
        let may_do = scripts.may_do(OwnerRow::of_row(id));
        let used = may_do.answers(EventKind::of::<Used>());
        let holds = [
            EventKind::of::<Activated>(),
            EventKind::of::<Deactivated>(),
            EventKind::of::<Interval>(),
            EventKind::of::<Struck>(),
            EventKind::of::<Dealt>(),
            EventKind::of::<SkillUsed>(),
        ];
        let holds = holds.into_iter().any(|kind| may_do.answers(kind));
        let lasts = scripts
            .of(OwnerRow::of_row(id))
            .iter()
            .any(|procedure| procedure.holds_rows());
        if !used {
            let passive = "nothing: a passive skill is never used, it holds while known";
            for (pointer, rule, stated) in [
                ("/range", "passive with a range", def.range.is_some()),
                ("/area", "passive with an area", def.area.is_some()),
                ("/mana", "passive that takes mana", def.mana.is_some()),
                (
                    "/cooldown",
                    "passive with a cooldown",
                    def.cooldown.is_some(),
                ),
                (
                    "/uses_up",
                    "passive that uses items up",
                    !def.uses_up.is_empty(),
                ),
                (
                    "/use_time",
                    "passive with a use time",
                    def.use_time.is_some(),
                ),
                ("/basic_attack", "passive basic attack", def.basic_attack),
            ] {
                if says(pointer, stated) {
                    check.error(pointer, rule, id.path(&content), passive);
                }
            }
        }
        let aimed = matches!(def.target, SkillTarget::Enemy | SkillTarget::Ally);
        if used && !aimed && says("/area", def.area.is_some()) {
            check.error(
                "/area",
                "area without targets",
                <&str>::from(def.target),
                "a target of enemies or allies",
            );
        }
        let stands = def.target == SkillTarget::User || def.area_from == AreaFrom::User;
        if used && stands && says("/range", def.range.is_some()) {
            check.error(
                "/range",
                "range from the user",
                id.path(&content),
                "none: it starts from the user",
            );
        }
        for (pointer, stated) in [
            ("/area_from", def.area_from != AreaFrom::default()),
            ("/max_targets", def.max_targets.is_some()),
        ] {
            if def.area.is_none() && says(pointer, stated) {
                check.error(pointer, "no area", id.path(&content), "an area beside it");
            }
        }
        for stat in [SkillStat::Power, SkillStat::Duration] {
            let mut reads = may_do.reaching::<ReadsStat>();
            if reads.any(|read| read.skill == id && read.stat == stat) && !def.states(stat) {
                let key = stat.key();
                check.gap(
                    format!("/{key}"),
                    format!("{} has no {key}", def.name),
                    format!("a {key}, since its script reads it"),
                );
            }
        }
        if used && !def.while_active.is_empty() {
            check.error(
                "/while_active",
                "active with rows that last",
                id.path(&content),
                "nothing: an active skill has nothing to last, give a status that holds it",
            );
        }
        if used && holds {
            check.error(
                "/script",
                "active answers an aspect event",
                id.path(&content),
                "only when it is used: what holds while known belongs on a skill of its own",
            );
        }
        loading.row_errors(id, check);
        if !used && !holds && !lasts && def.masters.is_empty() {
            let problem = ContentProblem::new(
                "does nothing",
                id.path(&content),
                "a script for when it is used, or something it holds while it is known",
            );
            loading.row_warning(id, "", problem);
        }
    }
}

pub const SKILL_RUNNER: RunnerKind = RunnerKind::new("skill");

/// A script that may use a skill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsesSkill(pub SkillId);

impl ReachDef for UsesSkill {}

/// A script that reads a number of a skill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadsStat {
    pub skill: SkillId,
    pub stat: SkillStat,
}

impl ReachDef for ReadsStat {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .runner(
            SKILL_RUNNER,
            RunnerSpec::named_row::<SkillDef>()
                .starting_with_world()
                .standing(Stands::AsSubject)
                .lasting_from::<Activated>(),
        )
        .binder(|loading, content, bind, _| bind.behave_table::<SkillDef>(loading, content));
    using::scripting(vocabulary);
    reset::scripting(vocabulary);
}

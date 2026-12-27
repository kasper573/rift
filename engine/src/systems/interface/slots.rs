//! What the engine needs of a game for its own jobs, slot by slot: the pointer's pictures, the
//! menu's, the marks over heads, the sounds and effects of what the engine itself does. Which slots
//! there are is the engine's; what fills each is the game's settings'.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use super::cursors::{CursorPicture, CursorShape};
use super::{InterfaceIcon, InterfaceSound};
use crate::core::audio::playback::SfxId;
use crate::core::card::CardKind;
use crate::core::content::{
    Content, ContentProblem, ImageRef, Loading, NEEDED, RowCheck, SETTINGS_FILE, SchemaMark,
    laid_as_group,
};
use crate::core::math::{ColorGradient, Rgb};
use crate::core::vfx::{
    ParamKind, PlayedVfx, SiteKind, Stage, VfxId, VfxPlay, VfxShaderId, check_site_layers,
};
use crate::systems::GameSettings;
use crate::systems::area::AreaId;
use crate::systems::attention::{AttentionMark, MarkPicture};
use crate::systems::chat::ChatChannel;
use crate::systems::notification::pop::{PopShader, TINT};
use crate::systems::screen::characters::glyph::CharacterCircle;
use crate::systems::skill::aim::{HOSTILE, MELEE};

/// Declares a table of slots: a field for each key of `$key`, holding what fills it.
macro_rules! slots {
    (
        $(#[$meta:meta])*
        pub struct $slots:ident of $key:ident: $value:ty {
            $($(#[$slot_meta:meta])* $slot:ident: $variant:ident,)+
        }
    ) => {
        $(#[$meta])*
        #[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[schemars(transform = laid_as_group)]
        pub struct $slots {
            $(
                $(#[$slot_meta])*
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[schemars(transform = SchemaMark::Blank.with("the starter's"))]
                #[schemars(transform = SchemaMark::Kept.with(true))]
                pub $slot: Option<$value>,
            )+
        }

        impl Slots for $slots {
            type Key = $key;
            type Value = $value;

            fn get(&self, key: $key) -> Option<&$value> {
                match key {
                    $($key::$variant => self.$slot.as_ref(),)+
                }
            }
        }
    };
}

/// A table of slots, each named by a key of its own.
pub trait Slots {
    type Key: Copy + Into<&'static str> + VariantArray;
    type Value;

    /// What fills the slot `key`, where anything does.
    fn get(&self, key: Self::Key) -> Option<&Self::Value>;

    /// What fills the slot `key` of the table the settings hold under `table`. Only a game checked
    /// for being whole has them all.
    fn filled(&self, table: &str, key: Self::Key) -> &Self::Value {
        let name: &str = key.into();
        self.get(key)
            .unwrap_or_else(|| panic!("the settings fill interface.{table}.{name}"))
    }

    /// Every slot nothing fills.
    fn empty(&self) -> Vec<&'static str> {
        Self::Key::VARIANTS
            .iter()
            .filter(|key| self.get(**key).is_none())
            .map(|key| (*key).into())
            .collect()
    }
}

/// What fills every job the engine has for a picture, a sound, an effect or a colour of the game's.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
#[schemars(transform = laid_as_group)]
pub struct InterfaceSettings {
    /// What the pointer looks like, by what a click there would do.
    pub cursors: CursorSlots,
    /// The pictures of the menu's tabs, and of mail.
    pub icons: IconSlots,
    /// The marks over the heads of those worth a visit, and on the map.
    pub marks: MarkSlots,
    /// Marks of the game's own, which a talk may show over whoever offers it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = laid_as_group)]
    pub own_marks: BTreeMap<String, MarkPicture>,
    /// What is heard as the interface is used and as the engine tells the player something.
    pub sounds: SoundSlots,
    /// What plays as the engine itself shows something happening.
    pub effects: EffectSlots,
    /// What draws the words that burst out of somebody.
    pub pops: PopSlots,
    /// The colour of each of chat's channels.
    pub chat_colours: ChatColourSlots,
    /// The two colours behind the picture on each kind of card.
    pub card_colours: CardColourSlots,
    /// The area seen behind character select, where an account's characters wait: never a world
    /// anybody plays in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the starter's"))]
    #[schemars(transform = SchemaMark::Kept.with(true))]
    pub character_select_area: Option<AreaId>,
    /// The circle of light under a character there.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the starter's"))]
    #[schemars(transform = SchemaMark::Kept.with(true))]
    pub character_circle: Option<CharacterCircle>,
}

slots! {
    /// What the pointer looks like.
    pub struct CursorSlots of CursorShape: CursorPicture {
        /// Shown over what a click does nothing to.
        default: Default,
        /// Shown over a button and anything else of the interface that takes a click.
        pointer: Pointer,
        /// Shown over what can be dragged.
        grab: Grab,
        /// Shown while something is dragged.
        grabbing: Grabbing,
        /// Shown over the edge of a window that can be resized.
        resize: Resize,
        /// Shown over ground the character can walk to.
        walk: Walk,
        /// Shown while the character is led by holding the button down.
        walk_held: WalkHeld,
        /// Shown over a way into another area.
        enter: Enter,
        /// Shown over somebody the character would attack.
        attack: Attack,
        /// Shown over an item on the ground.
        pick_up: PickUp,
        /// Shown over somebody to talk to.
        talk: Talk,
        /// Shown over a thing to use, and over what is harvested by hand.
        r#use: Use,
        /// Shown over a thing to open.
        open: Open,
        /// Shown over a thing to read.
        read: Read,
        /// Shown while a skill waits for the click that aims it.
        target: Target,
    }
}

slots! {
    /// The pictures the interface draws beside words.
    pub struct IconSlots of InterfaceIcon: ImageRef {
        /// The tab with the character and what they wear.
        character: Character,
        /// The tab with the skills.
        skills: Skills,
        /// The tab with the quests.
        quests: Quests,
        /// The tab with the map, and the link to a place in chat.
        map: Map,
        /// The tab with what happened lately.
        history: History,
        /// The tab with friends and the party.
        social: Social,
        /// The tab with the player's settings.
        settings: Settings,
        /// Beside a notice that mail has come.
        mail: Mail,
    }
}

slots! {
    /// The marks the engine itself puts over a head, the most pressing first. Each is a picture of
    /// 128 × 128 pixels.
    pub struct MarkSlots of AttentionMark: ImageRef {
        /// Over whoever a finished quest is handed in to.
        quest_ready: QuestReady,
        /// Over whoever has a quest to give.
        quest_offered: QuestOffered,
        /// Over whoever a finished quest that comes back is handed in to.
        repeatable_ready: RepeatableReady,
        /// Over whoever has a quest to give that comes back.
        repeatable_offered: RepeatableOffered,
        /// Over whoever a quest still under way ends at.
        quest_in_progress: QuestInProgress,
        /// Over whoever has a quest the character can't take yet.
        quest_locked: QuestLocked,
        /// Over whoever has something to say the player hasn't heard.
        news: News,
        /// Over a character who is talking to somebody.
        talking: Talking,
    }
}

slots! {
    /// The sounds of the interface and of what the engine tells the player.
    pub struct SoundSlots of InterfaceSound: SfxId {
        /// Heard as a window or a talk opens.
        ui_open: UiOpen,
        /// Heard as a window or a talk closes.
        ui_close: UiClose,
        /// Heard as the choice in hand moves, and as things are moved.
        ui_move: UiMove,
        /// Heard as something is chosen.
        ui_pick: UiPick,
        /// Heard as the player is told that something can't be done.
        ui_refuse: UiRefuse,
        /// Heard as something good comes in: a goal reached, a point spent.
        ui_chime: UiChime,
        /// Heard as a page or a tab is turned.
        ui_page: UiPage,
        /// Heard as money changes hands.
        coins: Coins,
        /// Heard as a quest is taken.
        quest_accepted: QuestAccepted,
        /// Heard as a quest is handed in.
        quest_completed: QuestCompleted,
        /// Heard as a quest is given up or failed.
        quest_abandoned: QuestAbandoned,
        /// Heard as the character reaches a level.
        level_up: LevelUp,
        /// Heard at each step of a quest's count.
        tally_tick: TallyTick,
        /// Heard as somebody becomes shielded.
        shield_gained: ShieldGained,
        /// Heard as somebody's last shield is gone.
        shield_lost: ShieldLost,
    }
}

/// An effect the engine itself plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum InterfaceEffect {
    Healed,
    Defeated,
    StruckWeak,
    StruckResisted,
    StruckImmune,
    Shielded,
    ShieldGained,
    ShieldAbsorbed,
    ShieldLost,
    LevelUp,
    SkillArea,
    SkillReach,
    SkillTarget,
}

slots! {
    /// The effects of what the engine itself shows happening.
    pub struct EffectSlots of InterfaceEffect: VfxId {
        /// Plays on somebody who is healed.
        healed: Healed,
        /// Plays on somebody who falls.
        defeated: Defeated,
        /// Plays on somebody a blow hurts more than usual.
        struck_weak: StruckWeak,
        /// Plays on somebody a blow hurts less than usual.
        struck_resisted: StruckResisted,
        /// Plays on somebody a blow doesn't hurt at all.
        struck_immune: StruckImmune,
        /// Plays over and over on somebody for as long as they are shielded.
        shielded: Shielded,
        /// Plays on somebody who becomes shielded.
        shield_gained: ShieldGained,
        /// Plays on somebody whose shield takes part of a blow.
        shield_absorbed: ShieldAbsorbed,
        /// Plays on somebody whose last shield is gone.
        shield_lost: ShieldLost,
        /// Plays on a character who reaches a level.
        level_up: LevelUp,
        /// Lies on the ground a skill being aimed would land on. It is told whether the skill is
        /// hostile and whether it is swung in melee.
        skill_area: SkillArea,
        /// Lies round the character as far as the skill being aimed reaches.
        skill_reach: SkillReach,
        /// Plays on each one the skill being aimed would land on. It is told whether the skill is
        /// hostile.
        skill_target: SkillTarget,
    }
}

slots! {
    /// What draws the words that burst out of somebody: shaders for text.
    pub struct PopSlots of PopShader: VfxShaderId {
        /// Draws what a script has pop up, unless it names a shader.
        pop: Pop,
        /// Draws the damage of a blow, in the colour its size has.
        damage_pop: DamagePop,
        /// Draws how much somebody is healed.
        heal_pop: HealPop,
        /// Draws the name of a status somebody gains, in its colour.
        status_pop: StatusPop,
        /// Draws what somebody shrugs off.
        immune_pop: ImmunePop,
        /// Draws the level a character reaches.
        level_pop: LevelPop,
        /// Draws that a craft failed.
        failure_pop: FailurePop,
    }
}

slots! {
    /// The colours chat's channels are told apart by.
    pub struct ChatColourSlots of ChatChannel: Rgb {
        /// The channel of everyone in the area.
        area: Area,
        /// The channel of the player's party.
        party: Party,
    }
}

slots! {
    /// The two colours behind the picture on a card, by the kind of card.
    pub struct CardColourSlots of CardKind: ColorGradient {
        /// Items worn or wielded.
        equipment: Equipment,
        /// Items used up.
        usable: Usable,
        /// Items that are neither: materials, keys, trophies.
        resource: Resource,
        /// Skills that are used.
        active_skill: ActiveSkill,
        /// Skills that always count.
        passive_skill: PassiveSkill,
        /// Quests.
        quest: Quest,
    }
}

/// What the interface of the game `content` is filled with.
pub fn of(content: &Content) -> &InterfaceSettings {
    &content.built::<GameSettings>().interface
}

/// The slots of a game still loading: none where its settings didn't read.
pub fn try_of(content: &Content) -> Option<&InterfaceSettings> {
    let settings = content.try_built::<GameSettings>();
    settings.map(|settings| &settings.interface)
}

impl InterfaceIcon {
    pub fn picture(self, content: &Content) -> &ImageRef {
        of(content).icons.filled("icons", self)
    }
}

impl InterfaceSound {
    pub fn id(self, content: &Content) -> SfxId {
        *of(content).sounds.filled("sounds", self)
    }
}

impl PopShader {
    pub fn id(self, content: &Content) -> VfxShaderId {
        *of(content).pops.filled("pops", self)
    }

    /// The params the engine sets of the shader: of a blow the colour its size has, and of a status
    /// the one it pops in.
    pub fn sets(self) -> &'static [(&'static str, ParamKind)] {
        match self {
            PopShader::DamagePop | PopShader::StatusPop => &[(TINT, ParamKind::Color)],
            _ => &[],
        }
    }
}

impl InterfaceEffect {
    pub fn id(self, content: &Content) -> VfxId {
        *of(content).effects.filled("effects", self)
    }

    /// The effect as the engine plays it, on the whole of whatever it plays on.
    pub fn play(self, content: &Content) -> VfxPlay {
        VfxPlay::of(self.id(content))
    }

    /// What the engine plays it on.
    fn site(self) -> SiteKind {
        match self {
            InterfaceEffect::SkillArea | InterfaceEffect::SkillReach => SiteKind::Area,
            _ => SiteKind::Actor,
        }
    }

    /// The params the engine sets of it.
    pub fn sets(self) -> &'static [(&'static str, ParamKind)] {
        match self {
            InterfaceEffect::SkillArea => &[(HOSTILE, ParamKind::Bool), (MELEE, ParamKind::Bool)],
            InterfaceEffect::SkillTarget => &[(HOSTILE, ParamKind::Bool)],
            _ => &[],
        }
    }
}

impl CardKind {
    /// The two colours behind the picture on a card of the kind.
    pub fn colours(self, content: &Content) -> ColorGradient {
        *of(content).card_colours.filled("card_colours", self)
    }
}

/// The effects that fill slots, each told of at its slot where it can't do its job.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    if content.try_built::<GameSettings>().is_none() {
        return Vec::new();
    }
    let effects = &of(content).effects;
    let slots = InterfaceEffect::VARIANTS.iter();
    let plays = slots.filter_map(|&slot| {
        Some(PlayedVfx {
            effect: *effects.get(slot)?,
            sites: vec![slot.site()],
            by: None,
        })
    });
    plays.collect()
}

/// Refuses what fills a slot and can't do its job.
pub fn check(loading: &mut Loading) {
    let content = loading.content();
    let interface = of(&content);
    let mut check = RowCheck::default();
    super::cursors::check_cursors(&content, interface, &mut check);
    crate::systems::attention::check_marks(&content, interface, &mut check);
    if let Some(circle) = &interface.character_circle {
        circle.check("/interface/character_circle", &mut check);
    }
    for &slot in InterfaceEffect::VARIANTS {
        let Some(effect) = interface.effects.get(slot) else {
            continue;
        };
        let name: &str = slot.into();
        let def = effect.get(&content);
        let pointer = format!("/interface/effects/{name}");
        check_site_layers(def, slot.site(), &pointer, &mut check);
        for (param, kind) in slot.sets() {
            if def.declares(param) != Some(*kind) {
                check.error(
                    &pointer,
                    "slot without its param",
                    format!("needs a {} named {param}", kind.said()),
                    format!("an effect that takes {param}"),
                );
            }
        }
    }
    for &slot in PopShader::VARIANTS {
        let Some(shader) = interface.pops.get(slot) else {
            continue;
        };
        let name: &str = slot.into();
        let def = shader.get(&content);
        let pointer = format!("/interface/pops/{name}");
        if def.stage != Stage::TEXT {
            check.error(
                &pointer,
                "shader of another stage",
                format!("a shader of the {} stage", def.stage.label()),
                format!("a shader of the {} stage", Stage::TEXT.label()),
            );
        }
        for (param, kind) in slot.sets() {
            if def.param(param).map(|param| param.kind()) != Some(*kind) {
                check.error(
                    &pointer,
                    "slot without its param",
                    format!("needs a {} named {param}", kind.said()),
                    format!("a shader that takes {param}"),
                );
            }
        }
    }
    for error in check.into_errors() {
        loading.json_error(SETTINGS_FILE, &error.pointer, error.problem);
    }
}

/// Tells of every slot neither the game nor its default settings fill.
pub fn check_filled(loading: &mut Loading) {
    let content = loading.content();
    let Some(interface) = try_of(&content) else {
        return;
    };
    let alone = [
        (
            "character_select_area",
            interface.character_select_area.is_none(),
        ),
        ("character_circle", interface.character_circle.is_none()),
    ];
    let empty = [
        ("cursors", "picture", interface.cursors.empty()),
        ("icons", "picture", interface.icons.empty()),
        ("marks", "picture", interface.marks.empty()),
        ("sounds", "sound", interface.sounds.empty()),
        ("effects", "effect", interface.effects.empty()),
        ("pops", "shader", interface.pops.empty()),
        ("chat_colours", "colour", interface.chat_colours.empty()),
        ("card_colours", "colours", interface.card_colours.empty()),
    ];
    let slots = empty.into_iter().flat_map(|(table, what, slots)| {
        slots
            .into_iter()
            .map(move |slot| (format!("{table}/{slot}"), what))
    });
    let alone = alone
        .into_iter()
        .filter(|(_, empty)| *empty)
        .map(|(slot, _)| (slot.to_owned(), "value"));
    for (slot, what) in slots.chain(alone) {
        loading.json_error(
            SETTINGS_FILE,
            &format!("/interface/{slot}"),
            ContentProblem::new(
                NEEDED,
                format!("interface.{}: no {what}", slot.replace('/', ".")),
                format!("a {what}, the game's own or the starter's"),
            )
            .gap(),
        );
    }
}

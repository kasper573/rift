//! A row as a sentence: how each step, heading and lasting row reads in words, with its values
//! standing in the sentence where the words name them.

use engine::core::content::{SchemaMark, table_of};
use engine::core::script::{FallsOn, Vocabulary};
use engine::systems::dialogue::text::ScriptText;
use serde_json::Value;
use ui::glyph::phosphor;

use super::boost::AmountUnit;
use super::{Held, formula, held};
use crate::forms::{self, FormCx};
use crate::project::Project;
use crate::schema::{self, SchemaKind};

/// What steps do, by which the menu that adds one groups them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Talk,
    Order,
    Body,
    Fight,
    Show,
    Goods,
    Quests,
    Open,
    World,
}

impl Group {
    pub const ALL: [Group; 9] = [
        Group::Talk,
        Group::Order,
        Group::Body,
        Group::Fight,
        Group::Show,
        Group::Goods,
        Group::Quests,
        Group::Open,
        Group::World,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Talk => "Talk",
            Group::Order => "Order",
            Group::Body => "Body",
            Group::Fight => "Fight",
            Group::Show => "Show",
            Group::Goods => "Goods",
            Group::Quests => "Quests and memory",
            Group::Open => "Open",
            Group::World => "World",
        }
    }
}

/// How a kind of row reads: a step, a heading or a row that lasts.
#[derive(Clone, Copy)]
pub struct Said {
    /// The word files write it with.
    pub word: &'static str,
    pub group: Group,
    pub icon: &'static str,
    /// What the menu that adds one calls it, and what it says under that.
    pub title: &'static str,
    pub about: &'static str,
    /// The sentence of a row: `{field}` a value, `{field:m}` one with its unit, `{field:unit}` one
    /// that says itself what it is counted in, `<…>` words that stand only while every value in
    /// them is set, `<?field …>` while a yes/no is yes, `<~field …>` while none of the fields is
    /// set, `*…*` what is said strongly, and after `;;` what stands at the right of the row.
    pub reads: &'static str,
    /// What a new row holds.
    pub starts: &'static str,
}

const fn step(
    word: &'static str,
    group: Group,
    icon: &'static str,
    (title, about): (&'static str, &'static str),
    reads: &'static str,
    starts: &'static str,
) -> Said {
    Said {
        word,
        group,
        icon,
        title,
        about,
        reads,
        starts,
    }
}

/// Every step, in the order the menu lists them within their groups.
pub const STEPS: &[Said] = &[
    step(
        "say",
        Group::Talk,
        phosphor::CHAT_TEXT,
        ("Say a line", "Words in the conversation box."),
        "<*{by}:* >“{text}”;;<{gesture}>",
        r#"{"text":""}"#,
    ),
    step(
        "choose",
        Group::Talk,
        phosphor::CHATS,
        (
            "Answers",
            "What the player may say, each with what it leads to.",
        ),
        "*answers*",
        r#"[{"label":""}]"#,
    ),
    step(
        "go_to",
        Group::Talk,
        phosphor::ARROW_BEND_DOWN_RIGHT,
        (
            "Go to a topic",
            "Jumps to a topic of the same thing, and doesn't come back.",
        ),
        "*go to* {topic}",
        "{}",
    ),
    step(
        "call_out",
        Group::Talk,
        phosphor::MEGAPHONE,
        ("Call out", "Words over its head, heard by those near."),
        "*call out* “{text}”<, heard within {within:m}>",
        r#"{"text":""}"#,
    ),
    step(
        "notify",
        Group::Talk,
        phosphor::BELL,
        ("Notify", "A notice on the screen of someone."),
        "*notify {who}*: {notice}",
        "{}",
    ),
    step(
        "show_item",
        Group::Talk,
        phosphor::PACKAGE,
        ("Show an item", "Holds an item's card up to someone."),
        "*show {who}* {item}",
        "{}",
    ),
    step(
        "if",
        Group::Order,
        phosphor::GIT_BRANCH,
        ("If", "Does its list only while a condition holds."),
        "*if* {holds}",
        r#"{"then":[]}"#,
    ),
    step(
        "random",
        Group::Order,
        phosphor::DICE_FIVE,
        (
            "One of",
            "Does one of its rows, each as likely as its share.",
        ),
        "*one of*",
        r#"[{"share":1,"do":[]},{"share":1}]"#,
    ),
    step(
        "repeat",
        Group::Order,
        phosphor::REPEAT,
        (
            "Repeat",
            "Does its list again: a number of times, while a condition holds, or for good.",
        ),
        "*repeat*< {times} times>< while {while}><~times,while  for good>",
        r#"{"do":[],"times":2}"#,
    ),
    step(
        "wait",
        Group::Order,
        phosphor::HOURGLASS,
        ("Wait", "Goes on after some seconds."),
        "*wait* {seconds:s}",
        r#"{"seconds":1}"#,
    ),
    step(
        "keep",
        Group::Order,
        phosphor::TAG,
        ("Keep a value", "Gives a value a name for the rows below."),
        "*keep* {name} = {value}<?for_good , for good>",
        "{}",
    ),
    step(
        "run",
        Group::Order,
        phosphor::PLAY_CIRCLE,
        (
            "Run a routine's topic",
            "Does a list of a routine as part of this one.",
        ),
        "*run* {routine}: {topic}<, {with}>",
        "{}",
    ),
    step(
        "animate",
        Group::Body,
        phosphor::PERSON_SIMPLE_RUN,
        ("Animate", "Plays a move or a gesture of the body."),
        "*animate {who}* <{move}><{gesture}><, at speed {rate}><?at_rest , only at rest>, {wait|apex}",
        "{}",
    ),
    step(
        "pose",
        Group::Body,
        phosphor::PERSON_ARMS_SPREAD,
        ("Pose", "Sits, sleeps or rests, or ends the pose."),
        "*pose* {pose}<?ends , ending it><?wait , waiting for it>",
        r#"{"pose":"sit"}"#,
    ),
    step(
        "move",
        Group::Body,
        phosphor::ARROWS_OUT_CARDINAL,
        (
            "Move",
            "Carries someone to a spot: on the ground, vanishing or through the air.",
        ),
        "*move {who}* to {to}, {by}<, facing {face}>",
        "{}",
    ),
    step(
        "hold_prop",
        Group::Body,
        phosphor::HAND_GRABBING,
        ("Hold a prop", "Puts a prop in the hand."),
        "*hold prop* {prop}<, in the hand of {who}>",
        "{}",
    ),
    step(
        "mount",
        Group::Body,
        phosphor::HORSE,
        ("Mount", "Seats someone on a mount."),
        "*mount {who}* on {mount}",
        "{}",
    ),
    step(
        "dismount",
        Group::Body,
        phosphor::PERSON_SIMPLE_WALK,
        ("Dismount", "Takes someone off what they ride."),
        "*dismount {who}*",
        "{}",
    ),
    step(
        "stance",
        Group::Body,
        phosphor::PERSON,
        (
            "Stance",
            "Has someone stand and move in a stance, or leave the one a step put them in.",
        ),
        "*stance* of *{who}*<: {stance}><~stance : back to their own>",
        "{}",
    ),
    step(
        "face",
        Group::Body,
        phosphor::COMPASS,
        ("Face", "Turns someone toward a spot or someone."),
        "*face {who}* toward {toward}",
        "{}",
    ),
    step(
        "change_look",
        Group::Body,
        phosphor::T_SHIRT,
        (
            "Change look",
            "Gives the creature another look, or other things in its hands.",
        ),
        "*change look* of *me*<, to {look}><, holding {holds}>",
        "{}",
    ),
    step(
        "damage",
        Group::Fight,
        phosphor::SWORD,
        (
            "Damage",
            "A blow to someone's health, or a drain of their mana.",
        ),
        "*damage {who}*, <{type}, >by {amount}<, taking {takes}>",
        "{}",
    ),
    step(
        "heal",
        Group::Fight,
        phosphor::HEART,
        ("Heal", "Gives back health or mana."),
        "*heal {who}* {amount}< {restores}>",
        r#"{"amount":"full"}"#,
    ),
    step(
        "apply",
        Group::Fight,
        phosphor::MAGIC_WAND,
        (
            "Give a status",
            "Puts the status on them, for some seconds.",
        ),
        "*give* {status} to *{who}* for {for:s}, power {power|1}",
        "{}",
    ),
    step(
        "remove",
        Group::Fight,
        phosphor::ERASER,
        ("Remove a status", "Takes statuses off them."),
        "*remove* {statuses|every status} from *{who}*<, {count} of them>",
        "{}",
    ),
    step(
        "strip_shield",
        Group::Fight,
        phosphor::SHIELD_SLASH,
        (
            "Strip shield",
            "Takes a share or so many points of their shields.",
        ),
        "*strip shield* of *{who}*< by {share} of it>< by {points} points>",
        r#"{"share":1}"#,
    ),
    step(
        "use_skill",
        Group::Fight,
        phosphor::LIGHTNING,
        ("Use a skill", "Has someone use a skill."),
        "*{who} uses* {skill}< at {at}><?lent , without knowing it>",
        "{}",
    ),
    step(
        "use_skills",
        Group::Fight,
        phosphor::LIGHTNING,
        (
            "Use its skills",
            "Uses the first of the creature's skills that can be used.",
        ),
        "*use its skills*",
        "{}",
    ),
    step(
        "attack",
        Group::Fight,
        phosphor::CROSSHAIR,
        ("Attack", "Goes after someone until they fall or get away."),
        "*attack* {target} within {within:m}, priority {priority}",
        r#"{"priority":5}"#,
    ),
    step(
        "set_attitude",
        Group::Fight,
        phosphor::SMILEY_ANGRY,
        (
            "Become friendly or hostile",
            "Changes how the creature stands to players.",
        ),
        "*become* {attitude}",
        r#"{"attitude":"hostile"}"#,
    ),
    step(
        "show",
        Group::Show,
        phosphor::SPARKLE,
        (
            "Show an effect",
            "Draws the effect at someone or somewhere.",
        ),
        "*show* {play.effect} at {at|@}<, drawn from {from}><?wait , waiting for it>;;<{play.params}><{play.part}>",
        r#"{"play":{"effect":""}}"#,
    ),
    step(
        "sound",
        Group::Show,
        phosphor::SPEAKER_HIGH,
        ("Sound", "Plays a sound where it happens."),
        "*sound* {sound}<, heard by {heard_by}>",
        "{}",
    ),
    step(
        "take",
        Group::Goods,
        phosphor::BACKPACK,
        (
            "Take items",
            "Takes items from their bag: all of them or none.",
        ),
        "*take* {items} from *{who}*",
        r#"{"items":[{"item":""}]}"#,
    ),
    step(
        "give",
        Group::Goods,
        phosphor::GIFT,
        ("Give an item", "Puts an item in their bag."),
        "*give* <{count} >{item} to *{who}*",
        "{}",
    ),
    step(
        "put_on",
        Group::Goods,
        phosphor::COAT_HANGER,
        ("Put on", "Has them wear or hold an item."),
        "*put* {item} on *{who}*",
        "{}",
    ),
    step(
        "take_off",
        Group::Goods,
        phosphor::COAT_HANGER,
        ("Take off", "Takes an item off them."),
        "*take* {item} off *{who}*",
        "{}",
    ),
    step(
        "drop_loot",
        Group::Goods,
        phosphor::TREASURE_CHEST,
        ("Drop loot", "Leaves items on the ground."),
        "*drop loot* {items}<~from_bag < at {at}>><?from_bag , out of the bag of {who}>",
        r#"{"items":[{"item":""}]}"#,
    ),
    step(
        "clear_loot",
        Group::Goods,
        phosphor::BROOM,
        ("Clear loot", "Takes what lies on the ground away."),
        "*clear loot* within {within:m}< of {at}>",
        "{}",
    ),
    step(
        "give_experience",
        Group::Goods,
        phosphor::STAR,
        ("Give experience", "Experience for someone."),
        "*give* {amount} experience to *{who}*",
        "{}",
    ),
    step(
        "ask_for_items",
        Group::Goods,
        phosphor::TRAY,
        ("Ask for items", "Opens a window they put items in."),
        "*ask {who} for items*: {title}, {slots} slots",
        r#"{"title":"","slots":1}"#,
    ),
    step(
        "take_offered",
        Group::Goods,
        phosphor::TRAY,
        (
            "Take what was offered",
            "Takes the items they put in the window.",
        ),
        "*take what {who} offered*",
        "{}",
    ),
    step(
        "teach_recipe",
        Group::Goods,
        phosphor::BOOK_OPEN,
        ("Teach a recipe", "They know the recipe from then on."),
        "*teach {who}* {recipe} of {book}",
        "{}",
    ),
    step(
        "offer_quest",
        Group::Quests,
        phosphor::FLAG,
        (
            "Offer a quest",
            "Shows the quest's card, with Accept and Decline.",
        ),
        "*offer* {quest}< to {who}>;;<?asks the quest's card, with Accept and Decline>",
        r#"{"asks":true}"#,
    ),
    step(
        "hand_in",
        Group::Quests,
        phosphor::FLAG_CHECKERED,
        (
            "Hand in a quest",
            "Takes the quest back and gives its reward.",
        ),
        "*hand in* {quest}< for {who}>",
        "{}",
    ),
    step(
        "finish_task",
        Group::Quests,
        phosphor::CHECK_SQUARE,
        ("Finish a task", "Counts a task of a quest as done."),
        "*finish task* {task}< of {quest}>< for {who}>",
        "{}",
    ),
    step(
        "decide",
        Group::Quests,
        phosphor::SIGNPOST,
        ("Decide", "Takes one of the ways a quest can go."),
        "*decide* {quest}: {path}< for {who}>",
        "{}",
    ),
    step(
        "fail_quest",
        Group::Quests,
        phosphor::X_CIRCLE,
        ("Fail a quest", "The quest is failed for them."),
        "*fail* {quest}< for {who}>",
        "{}",
    ),
    step(
        "remember",
        Group::Quests,
        phosphor::BRAIN,
        ("Remember", "Has the game remember something about them."),
        "*remember* {memory}< = {value}> of *{who}*",
        "{}",
    ),
    step(
        "open_shop",
        Group::Open,
        phosphor::STOREFRONT,
        ("Open a shop", "Opens the shop's window."),
        "*open* {shop}< for {who}>",
        "{}",
    ),
    step(
        "open_crafting",
        Group::Open,
        phosphor::HAMMER,
        ("Open crafting", "Opens a window of recipes to make."),
        "*open crafting* {title}< for {who}>",
        r#"{"title":"","books":[]}"#,
    ),
    step(
        "open_market",
        Group::Open,
        phosphor::SCALES,
        ("Open the market", "Opens the market between players."),
        "*open the market*< for {who}>",
        "{}",
    ),
    step(
        "open_look_change",
        Group::Open,
        phosphor::USER_SWITCH,
        ("Open a look change", "Lets them change how they look."),
        "*open a look change*< for {who}>",
        "{}",
    ),
    step(
        "ask_skill_reset",
        Group::Open,
        phosphor::ARROW_COUNTER_CLOCKWISE,
        (
            "Ask to reset skills",
            "Asks them whether to take their skill points back.",
        ),
        "*ask {who} to reset skills*",
        "{}",
    ),
    step(
        "reset_skills",
        Group::Open,
        phosphor::ARROW_COUNTER_CLOCKWISE,
        ("Reset skills", "Gives them their skill points back."),
        "*reset skills* of *{who}*",
        "{}",
    ),
    step(
        "list_commands",
        Group::Open,
        phosphor::LIST_BULLETS,
        (
            "List the commands",
            "Tells them what they may type in chat.",
        ),
        "*list the commands* to *{who}*",
        "{}",
    ),
    step(
        "send_to",
        Group::World,
        phosphor::MAP_PIN,
        ("Send to", "Puts someone somewhere else."),
        "*send {who}* to {to}",
        "{}",
    ),
    step(
        "enter_instance",
        Group::World,
        phosphor::DOOR_OPEN,
        ("Enter an instance", "Takes them into an area of their own."),
        "*enter an instance*: *{who}* to {to}, back to {return_to}",
        "{}",
    ),
    step(
        "spawn",
        Group::World,
        phosphor::PAW_PRINT,
        ("Spawn", "Brings creatures into the world."),
        "*spawn* <{count} >{npc}< at {at}>, spread over {spread:m}",
        r#"{"spread":0}"#,
    ),
    step(
        "place",
        Group::World,
        phosphor::CUBE,
        ("Place a prop", "Stands a prop in the world."),
        "*place* {prop} at {at|@}",
        "{}",
    ),
    step(
        "despawn",
        Group::World,
        phosphor::GHOST,
        ("Despawn", "Takes someone out of the world."),
        "*despawn {who}*",
        "{}",
    ),
    step(
        "wake",
        Group::World,
        phosphor::SUN,
        ("Wake a life", "Has a life of the area come."),
        "*wake* {life}",
        "{}",
    ),
    step(
        "set_left",
        Group::World,
        phosphor::LEAF,
        (
            "Set how many are left",
            "Says how much a thing to harvest still holds.",
        ),
        "*set how many are left* of {who} to {left}",
        "{}",
    ),
    step(
        "walk_to",
        Group::World,
        phosphor::FOOTPRINTS,
        ("Walk to", "Walks to a spot or someone."),
        "*walk to* {to} within {within:m}, priority {priority}",
        r#"{"priority":5}"#,
    ),
    step(
        "wander",
        Group::World,
        phosphor::SHUFFLE,
        ("Wander", "Strolls about where it lives."),
        "*wander*< within {within:m}>, priority {priority}",
        r#"{"priority":1}"#,
    ),
];

const fn heading(
    word: &'static str,
    icon: &'static str,
    (title, about): (&'static str, &'static str),
    reads: &'static str,
) -> Said {
    Said {
        word,
        group: Group::Order,
        icon,
        title,
        about,
        reads,
        starts: r#"{"do":[]}"#,
    }
}

/// Every heading: `title` what the menu calls it, `about` who *them* is under it where the
/// heading is about someone, and `reads` the heading as it stands on the page.
pub const HEADINGS: &[Said] = &[
    heading(
        "when_talked_to",
        phosphor::CHAT_TEXT,
        ("When talked to", "who talks"),
        "When talked to",
    ),
    heading(
        "when_used",
        phosphor::HAND_POINTING,
        ("When used", "who it is used on"),
        "When used",
    ),
    heading(
        "when_started",
        phosphor::PLAY_CIRCLE,
        ("When it starts", ""),
        "When it starts",
    ),
    heading(
        "when_ended",
        phosphor::STOP,
        ("When it ends", ""),
        "When it ends",
    ),
    heading(
        "every",
        phosphor::TIMER,
        ("Every so often", ""),
        "Every {seconds:s}",
    ),
    heading(
        "when_hit",
        phosphor::SHIELD,
        ("When hit", "who struck"),
        "When hit< by {by}>",
    ),
    heading(
        "when_hitting",
        phosphor::SWORD,
        ("When hitting", "who is struck"),
        "When hitting< with {by}>",
    ),
    heading(
        "when_using_skill",
        phosphor::LIGHTNING,
        ("When using a skill", ""),
        "When using a skill< of type {skills}>",
    ),
    heading(
        "when_near",
        phosphor::EYE,
        ("When someone comes near", "who comes near"),
        "When someone comes near · within {within:m}< · {who}>< · {npc}>",
    ),
    heading(
        "when_attacked",
        phosphor::CROSSHAIR,
        ("When attacked", "who attacks"),
        "When attacked",
    ),
    heading(
        "when_defeated",
        phosphor::SKULL,
        ("When defeated", "who is credited, if anyone"),
        "When defeated",
    ),
    heading(
        "when_told",
        phosphor::EAR,
        ("When told", "who says it"),
        "When told {words} · within {within:m}",
    ),
    heading(
        "when_entered",
        phosphor::SIGN_IN,
        ("When entered", "who steps in"),
        "When entered< · {place}>< · {who}><?first  · the first time>",
    ),
    heading(
        "when_left",
        phosphor::SIGN_OUT,
        ("When left", "who steps out"),
        "When left< · {place}>< · {who}>",
    ),
    heading("when_time", phosphor::CLOCK, ("At a time", ""), "At {time}"),
    heading(
        "when_traded",
        phosphor::COINS,
        ("When someone trades", "the customer"),
        "When someone {deal|buys}< {item}>",
    ),
    heading(
        "when_sent",
        phosphor::TERMINAL_WINDOW,
        ("When sent", ""),
        "When sent",
    ),
    heading(
        "when_quest",
        phosphor::FLAG,
        ("When the quest turns", "whose quest it is"),
        "When {turns}",
    ),
    heading(
        "when_levelled",
        phosphor::TREND_UP,
        ("When someone levels up", "who reached a level"),
        "When someone levels up",
    ),
    heading(
        "when_died",
        phosphor::SKULL,
        ("When someone falls", "who fell"),
        "When someone falls< · {who}>",
    ),
    heading(
        "when_crafted",
        phosphor::HAMMER,
        ("When crafted", "who made it"),
        "When crafted< · {item}>",
    ),
    heading(
        "when_harvested",
        phosphor::PLANT,
        ("When harvested", "who works it"),
        "When harvested< · {item}><?emptied  · as the last is taken>",
    ),
    heading(
        "when_picked_up",
        phosphor::HAND_GRABBING,
        ("When picked up", ""),
        "When picked up",
    ),
];

const fn lasting(
    word: &'static str,
    icon: &'static str,
    (title, about): (&'static str, &'static str),
    reads: &'static str,
    starts: &'static str,
) -> Said {
    Said {
        word,
        group: Group::Fight,
        icon,
        title,
        about,
        reads,
        starts,
    }
}

/// Every row that holds for as long as a state lasts.
pub const ROWS: &[Said] = &[
    lasting(
        BOOSTS,
        phosphor::TREND_UP,
        ("Boost a stat", "Adds points, or a share, to a stat."),
        "*boost* {stat} by {by:unit}< when {when}>",
        r#"{"stat":"max_health"}"#,
    ),
    lasting(
        "resist",
        phosphor::SHIELD_CHECK,
        ("Resist damage", "Takes a share off blows."),
        "*resist* {damage|every damage} by {by}< when {when}>",
        "{}",
    ),
    lasting(
        "empower",
        phosphor::BARBELL,
        ("Empower blows", "Adds a share to the blows it deals."),
        "*empower* <{skills} ><{damage} >blows by {by}< against {against}>< when {when}>",
        "{}",
    ),
    lasting(
        "ward",
        phosphor::SHIELD_PLUS,
        ("Ward off statuses", "Those statuses can't be put on."),
        "*ward off* {statuses|every status}< when {when}>",
        "{}",
    ),
    lasting(
        "ban",
        phosphor::PROHIBIT,
        ("Ban", "What the bearer may not do."),
        "*ban* {acts}",
        r#"{"acts":["move"]}"#,
    ),
    lasting(
        "exempt",
        phosphor::GHOST,
        ("Exempt", "Can't be moved, or can't be singled out."),
        "*exempt from* {from}",
        r#"{"from":["displacement"]}"#,
    ),
    lasting(
        "perceive",
        phosphor::EYE,
        ("Perceive", "Sees the concealed."),
        "*perceive the concealed*< within {within:m}>",
        "{}",
    ),
    lasting(
        "conceal",
        phosphor::EYE_SLASH,
        ("Conceal", "Unseen by those who don't perceive."),
        "*concealed*",
        "{}",
    ),
    lasting(
        "shield",
        phosphor::SHIELD,
        ("Shield", "Takes blows before health."),
        "*shield* of {points} points<?stays , staying when spent>",
        "{}",
    ),
];

/// How a word a field holds is said in a row, where that is not the word itself.
const SAID_AS: &[(&str, &str, &str, &str)] = &[
    ("animate", "wait", "apex", "go on when it lands"),
    ("animate", "wait", "end", "go on when it ends"),
    ("animate", "wait", "none", "go on at once"),
    ("apply", "for", "until_removed", "until removed"),
    ("heal", "amount", "full", "full"),
    ("resist", "by", "immune", "all of it"),
    ("when_quest", "turns", "accepted", "accepted"),
    ("when_traded", "deal", "cant_afford", "can't afford"),
    ("say", "by", "them", "them"),
    ("say", "by", "narrator", "the narrator"),
];

/// How what a field holds reads, where it holds fields of its own: by the field of a step, or by
/// the one key a choice of shapes is written with.
const HELD_AS: &[(&str, &str, &str)] = &[
    ("take", "items", "<{count} >{item}"),
    ("drop_loot", "items", "<{count} >{item}"),
    ("move", "ground", "walking at {speed} m a second"),
    ("move", "vanish", "vanishing for {seconds:s}"),
    ("move", "air", "through the air for {seconds:s}"),
    ("ban", "skills", "skills< of {of}>< but {but}>"),
    (
        "remove",
        "statuses",
        "<{status}>< of {kinds}><?harmful  that harm>",
    ),
    (
        "ward",
        "statuses",
        "<{status}>< of {kinds}><?harmful  that harm>",
    ),
];

/// A kind of row that comes down to one amount, which the table of a kind holds in a cell.
#[derive(Debug, PartialEq)]
pub struct Counted {
    pub word: &'static str,
    /// The value that is the amount.
    pub amount: &'static str,
    /// What the row is called without its amount: rows it calls alike are told apart by no more.
    pub reads: &'static str,
}

impl Counted {
    pub fn of(word: &str) -> Option<&'static Counted> {
        COUNTED.iter().find(|counted| counted.word == word)
    }
}

pub const COUNTED: &[Counted] = &[
    Counted {
        word: "boost",
        amount: "by",
        reads: "boost {stat}< when {when}>",
    },
    Counted {
        word: "resist",
        amount: "by",
        reads: "resist {damage|every damage}< when {when}>",
    },
    Counted {
        word: "empower",
        amount: "by",
        reads: "empower <{skills} ><{damage} >blows< against {against}>< when {when}>",
    },
    Counted {
        word: "shield",
        amount: "points",
        reads: "shield<?stays , staying when spent>",
    },
    Counted {
        word: "damage",
        amount: "amount",
        reads: "damage",
    },
    Counted {
        word: "heal",
        amount: "amount",
        reads: "heal",
    },
];

/// The step a skill starts with a value typed, that value, and what is typed: a blow as strong as
/// whoever uses it, times the skill's own power.
pub const STARTS_ON_A_SKILL: (&str, &str, &str) = ("damage", "amount", "damage(me) * power");
/// The value of a step that can be as strong as the skill whose step it is, and what is typed for
/// that.
pub const STRONG_AS_ITS_SKILL: (&str, &str, &str) = ("apply", "power", "power");
/// The step that gives a status, with the fields that name it and say for how long, and the one
/// that takes it off, with where it names it.
pub const GIVES: (&str, &str, &str) = ("apply", "status", "for");
pub const TAKES_OFF: (&str, &str, &str) = ("remove", "statuses", "status");
/// The row that boosts a stat, whose amount is counted in points or in percent.
pub const BOOSTS: &str = "boost";
/// The step whose row says what it comes to, and the value of it that does.
pub const COMES_TO: (&str, &str) = ("damage", "amount");
/// The steps that act on a thing that is there already: no thing is made for them from the menu,
/// so a new item is made to be given.
pub const ACTS_ON_WHAT_IS: &[&str] = &["show_item", "take"];
/// The step that holds answers, which stand in the list as rows of their own.
pub const ANSWERS: &str = "choose";
/// The step that does a list only while a condition holds, and those that offer a quest and take
/// it back.
pub const BRANCHES_ON: &str = "if";
pub const OFFERS: &str = "offer_quest";
pub const HANDS_IN: &str = "hand_in";
/// The headings of a routine a creature fights from, the one among them that only answers an
/// attack, the step that has it use its skills, the one that attacks, and the one that says how
/// it stands to players with the field that says so.
pub const FIGHTS_FROM: &[&str] = &["when_started", ANSWERS_ATTACKS, "when_near"];
pub const ANSWERS_ATTACKS: &str = "when_attacked";
pub const USES_SKILLS: &str = "use_skills";
pub const ATTACKS: &str = "attack";
pub const ATTITUDE: (&str, &str) = ("set_attitude", "attitude");
/// The step that says a line, and the one that jumps to a topic.
pub const SAYS: &str = "say";
pub const GOES_TO: &str = "go_to";
/// The step that does a list of a routine, with the fields that name the routine and the list.
pub const RUNS: (&str, &str, &str) = ("run", "routine", "topic");
/// The heading of what a skill or an item does as it is used.
pub const USED: &str = "when_used";
/// The heading whose steps are typed as a talk.
pub const TALK: &str = "when_talked_to";

/// How a row of the list a step holds reads, by the step's word: `title` is what adds one.
pub const BRANCHES: &[Said] = &[
    Said {
        word: ANSWERS,
        group: Group::Talk,
        icon: phosphor::CHAT_CIRCLE,
        title: "Add answer",
        about: "",
        reads: "› “{label}”<, if {requires}>",
        starts: r#"{"label":""}"#,
    },
    Said {
        word: "random",
        group: Group::Order,
        icon: phosphor::DICE_FIVE,
        title: "Add row",
        about: "",
        reads: "*share* {share}",
        starts: r#"{"share":1}"#,
    },
];

pub fn branch_said(word: &str) -> Option<&'static Said> {
    BRANCHES.iter().find(|said| said.word == word)
}

/// The list of a line done when whoever is talked to leaves, which is offered on the first of a
/// run of lines and holds for all of them.
pub const IF_THEY_LEAVE: (&str, &str) = (SAYS, "else");

/// The step that keeps a value, and its field that says it is kept for good.
pub const KEPT_FOR_GOOD: (&str, &str) = ("keep", "for_good");

/// What the lists inside a step are headed by, where they have a heading.
const LISTS: &[(&str, &str, &str)] = &[
    ("if", "else", "Else"),
    ("say", "else", "If they leave"),
    ("apply", "then", "Then"),
    ("apply", "else", "If a ward kept it off"),
    ("attack", "then", "When it fell"),
    ("attack", "else", "If it got away"),
    ("move", "then", "Once moved"),
];

pub fn step_said(word: &str) -> Option<&'static Said> {
    STEPS.iter().find(|said| said.word == word)
}

pub fn heading_said(word: &str) -> Option<&'static Said> {
    HEADINGS.iter().find(|said| said.word == word)
}

pub fn row_said(word: &str) -> Option<&'static Said> {
    ROWS.iter().find(|said| said.word == word)
}

/// What the list in `field` of a step is headed by.
pub fn list_heading(word: &str, field: &str) -> Option<&'static str> {
    LISTS
        .iter()
        .find(|(step, list, _)| *step == word && *list == field)
        .map(|(_, _, heading)| *heading)
}

/// The fields the sentences name, each by the word of what holds it: for whoever checks that
/// every one of them is a field its kind has.
pub fn fields_named() -> Vec<(&'static str, String)> {
    let mut named = Vec::new();
    for said in STEPS.iter().chain(HEADINGS).chain(ROWS) {
        for field in fields_of(said.reads) {
            named.push((said.word, field));
        }
    }
    for counted in COUNTED {
        let told = fields_of(counted.reads).into_iter();
        let stated = std::iter::once(counted.amount.to_owned());
        named.extend(told.chain(stated).map(|field| (counted.word, field)));
    }
    for (word, field, _, _) in SAID_AS {
        named.push((*word, (*field).to_owned()));
    }
    for (word, field, _) in LISTS {
        named.push((*word, (*field).to_owned()));
    }
    named.push((STRONG_AS_ITS_SKILL.0, STRONG_AS_ITS_SKILL.1.to_owned()));
    named.push((GIVES.0, GIVES.1.to_owned()));
    named.push((GIVES.0, GIVES.2.to_owned()));
    named.push((TAKES_OFF.0, format!("{}.{}", TAKES_OFF.1, TAKES_OFF.2)));
    named.push((KEPT_FOR_GOOD.0, KEPT_FOR_GOOD.1.to_owned()));
    named.push((ATTITUDE.0, ATTITUDE.1.to_owned()));
    named.push((RUNS.0, RUNS.1.to_owned()));
    named.push((RUNS.0, RUNS.2.to_owned()));
    named
}

pub(super) fn fields_of(reads: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut rest = reads;
    while let Some(at) = rest.find(['{', '?', '~']) {
        let ends = |c: char| matches!(c, '}' | ':' | '|' | ' ');
        let after = &rest[at + 1..];
        let end = after.find(ends).unwrap_or(after.len());
        let begun = rest.as_bytes()[at];
        if begun == b'{' || rest[..at].ends_with('<') {
            fields.extend(after[..end].split(',').map(str::to_owned));
        }
        rest = &after[end..];
    }
    fields.retain(|field| field != WHO_FIELD);
    fields
}

/// A stretch of a row.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Words {
        text: String,
        strong: bool,
    },
    /// A value: where it stands under the row, and how it reads.
    Value {
        at: String,
        said: String,
        look: Look,
        strong: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Formula,
    Thing,
    Plain,
    /// What applies while the value is left alone.
    Unset,
    /// A value the row can't do without.
    Needed,
}

/// A row laid out: its sentence, what stands at its right, and what it lacks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub pieces: Vec<Piece>,
    pub beside: Vec<Piece>,
    /// What the row lacks, in words: *a time*.
    pub needs: Option<String>,
    /// The fields the sentence names.
    pub named: Vec<String>,
}

impl Laid {
    /// The row as plain words.
    pub fn words(&self) -> String {
        words_of(&self.pieces)
    }

    pub fn beside_words(&self) -> String {
        words_of(&self.beside)
    }
}

fn words_of(pieces: &[Piece]) -> String {
    let said = pieces.iter().map(|piece| match piece {
        Piece::Words { text, .. } => text.as_str(),
        Piece::Value { said, .. } => said.as_str(),
    });
    said.collect()
}

/// Who is known where a row stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    /// Whether whoever does it has a body to act on.
    pub me: bool,
    /// Whether the heading the row stands under is about someone.
    pub them: bool,
}

impl Known {
    pub const BOTH: Known = Known {
        me: true,
        them: true,
    };

    pub fn nobody(self) -> bool {
        !self.me && !self.them
    }

    /// Whom what falls on `falls_on` is about here: nobody where neither is known.
    fn word(self, falls_on: FallsOn) -> Option<&'static str> {
        match falls_on {
            FallsOn::Them if self.them => Some("them"),
            _ => self.me.then_some("me"),
        }
    }
}

const WHO_FIELD: &str = "who";
const AT_FIELD: &str = "at";
/// The steps done somewhere, with whom that is by while the step doesn't say where.
const DONE_AT: &[(&str, FallsOn)] = &[
    ("show", FallsOn::Them),
    ("place", FallsOn::Them),
    ("drop_loot", FallsOn::Me),
    ("clear_loot", FallsOn::Me),
    ("spawn", FallsOn::Me),
];
const BESIDE: &str = ";;";
/// Stands in a sentence for whoever the row falls on while it names nobody.
const FALLS_ON: &str = "@";
/// The unit of a value whose row says what it is counted in.
const ITS_UNIT: &str = "unit";
const NEEDED_BOX: &str = "[   ]";

/// Whether the value at `path` says whom or where a step is for.
pub fn says_whom(path: &str) -> bool {
    let field = path.rsplit('/').next();
    field.is_some_and(|field| [WHO_FIELD, AT_FIELD].contains(&field))
}

/// Lays the row `body` of the kind `said` out as its sentence, `shape` being what its type says
/// it holds and `known` who is known where it stands.
pub fn lay(cx: &FormCx, said: &Said, shape: &Value, body: &Value, known: Known) -> Laid {
    lay_in(cx.project, cx.root, said, (shape, body), known)
}

/// The row `body` laid out as [`lay`] does, `root` being what holds the shapes it is made of.
pub(crate) fn lay_in(
    project: &Project,
    root: &Value,
    said: &Said,
    (shape, body): (&Value, &Value),
    known: Known,
) -> Laid {
    let vocabulary = Vocabulary::get();
    let is_step = vocabulary.step_names().any(|step| step == said.word);
    let falls_on = match is_step.then(|| vocabulary.falls_on(said.word)).flatten() {
        Some(falls_on) => known.word(falls_on),
        None => Some("me"),
    };
    let done_at = DONE_AT.iter().find(|(word, _)| *word == said.word);
    let nowhere = is_step && done_at.is_some_and(|(_, by)| known.word(*by).is_none());
    let mut laying = Laying {
        falls_on,
        nowhere,
        ..Laying::of(project, root, said.word)
    };
    let (reads, beside) = said.reads.split_once(BESIDE).unwrap_or((said.reads, ""));
    let mut laid = Laid::default();
    laying.lay(reads, shape, body, "", &mut laid.pieces);
    laying.lay(beside, shape, body, "", &mut laid.beside);
    let needs = laying.needs.or_else(|| lacked(root, shape, body));
    let needs: Vec<String> = needs
        .into_iter()
        .chain(laying.needs_whom.map(str::to_owned))
        .collect();
    laid.needs = (!needs.is_empty()).then(|| ui::words::join_and(&needs));
    laid.named = laying.named;
    laid
}

/// The row `body` of the kind `counted`, of the shape `shape`, laid out by what it is called.
pub(super) fn counted_said(
    project: &Project,
    root: &Value,
    counted: &Counted,
    (shape, body): (&Value, &Value),
) -> Laid {
    let mut laid = Laid::default();
    Laying::of(project, root, counted.word).lay(counted.reads, shape, body, "", &mut laid.pieces);
    laid
}

/// How `value`, of the shape `shape`, reads in the field `field` of a row written with `word`.
pub(super) fn value_said(
    project: &Project,
    root: &Value,
    (word, field): (&str, &str),
    shape: &Value,
    value: &Value,
) -> String {
    let shape = schema::non_null(root, shape);
    Laying::of(project, root, word).said(field, shape, value).0
}

/// What the row `body`, of the shape `shape`, can't be without and hasn't,
/// in words: a value it must state, or a step in a list it must hold.
pub fn lacked(root: &Value, shape: &Value, body: &Value) -> Option<String> {
    let shape = schema::non_null(root, shape);
    schema::required(shape).into_iter().find_map(|field| {
        let steps = matches!(
            held(root, schema::property(shape, field)),
            Held::Steps(_) | Held::Else(_)
        );
        match body.get(field) {
            Some(Value::Array(rows)) if steps => rows.is_empty().then(|| "a step".to_owned()),
            None if steps => Some("a step".to_owned()),
            Some(held) if !names_nothing(held) => None,
            _ => Some(needed_words(root, field, schema::property(shape, field))),
        }
    })
}

/// What a heading of the shape `shape` that holds `body` waits for and doesn't say, in words: its
/// values it can't be without, a list of them with nothing in it saying as little as none.
pub fn waited_for(root: &Value, shape: &Value, body: &Value) -> Option<String> {
    let shape = schema::non_null(root, shape);
    let lacks = |field: &&str| {
        let listed = body.get(*field).and_then(Value::as_array);
        body.get(*field).is_none_or(names_nothing) || listed.is_some_and(Vec::is_empty)
    };
    let needs: Vec<String> = (schema::required(shape).into_iter())
        .map(|field| (field, schema::property(shape, field)))
        .filter(|(_, held_shape)| !matches!(held(root, held_shape), Held::Steps(_) | Held::Else(_)))
        .filter(|(field, _)| lacks(field))
        .map(|(field, held_shape)| needed_words(root, field, held_shape))
        .collect();
    (!needs.is_empty()).then(|| ui::words::join_and(&needs))
}

fn names_nothing(value: &Value) -> bool {
    value.is_null() || value.as_str() == Some("")
}

/// What a row that lacks its value `field`, of the shape `shape`, is said to need.
fn needed_words(root: &Value, field: &str, shape: &Value) -> String {
    SchemaMark::Lacked.text_on(shape).map_or_else(
        || {
            let name = field.rsplit('.').next().unwrap_or(field).replace('_', " ");
            match schema::kind(root, schema::non_null(root, shape)) {
                SchemaKind::Array(_) | SchemaKind::Map(_) => name,
                _ => format!("{} {name}", ui::words::article(&name)),
            }
        },
        str::to_owned,
    )
}

struct Laying<'a> {
    project: &'a Project,
    root: &'a Value,
    word: &'a str,
    /// Whom the row falls on while it names nobody.
    falls_on: Option<&'a str>,
    /// Whether the row is done somewhere that only it can say.
    nowhere: bool,
    named: Vec<String>,
    needs: Option<String>,
    /// Whom or where the row must say it is for, there being nobody it falls on.
    needs_whom: Option<&'static str>,
}

impl<'a> Laying<'a> {
    fn of(project: &'a Project, root: &'a Value, word: &'a str) -> Laying<'a> {
        Laying {
            project,
            root,
            word,
            falls_on: Some("me"),
            nowhere: false,
            named: Vec::new(),
            needs: None,
            needs_whom: None,
        }
    }

    /// Lays `reads` out over `body`, which stands at `under` within the row.
    fn lay(
        &mut self,
        reads: &str,
        shape: &Value,
        body: &Value,
        under: &str,
        into: &mut Vec<Piece>,
    ) {
        let mut strong = false;
        let mut words = String::new();
        let mut rest = reads;
        let flush = |words: &mut String, strong: bool, into: &mut Vec<Piece>| {
            if !words.is_empty() {
                into.push(Piece::Words {
                    text: std::mem::take(words),
                    strong,
                });
            }
        };
        while let Some(next) = rest.chars().next() {
            rest = &rest[next.len_utf8()..];
            match next {
                '*' => {
                    flush(&mut words, strong, into);
                    strong = !strong;
                }
                '{' => {
                    let end = rest.find('}').unwrap_or(rest.len());
                    flush(&mut words, strong, into);
                    self.value((&rest[..end], strong), shape, body, under, into);
                    rest = rest.get(end + 1..).unwrap_or_default();
                }
                '<' => {
                    let end = closing(rest);
                    let within = &rest[..end];
                    rest = rest.get(end + 1..).unwrap_or_default();
                    if let Some(shown) = self.stands(within, shape, body) {
                        flush(&mut words, strong, into);
                        self.lay(shown, shape, body, under, into);
                    }
                }
                other => words.push(other),
            }
        }
        flush(&mut words, strong, into);
    }

    /// What of the words in `within` stands, when they do: all of them while every value they
    /// name is set, or what follows their condition while it holds.
    fn stands<'r>(&self, within: &'r str, shape: &Value, body: &Value) -> Option<&'r str> {
        let set = |field: &str| {
            self.at(shape, body, field)
                .1
                .is_some_and(|held| !names_nothing(held))
        };
        let stands = |field: &str| set(field) || self.must_say(field).is_some();
        let conditioned = |sign: char| {
            let (fields, shown) = within.strip_prefix(sign)?.split_once(' ')?;
            Some((fields, shown))
        };
        if let Some((field, shown)) = conditioned('?') {
            let yes = self.at(shape, body, field).1.and_then(Value::as_bool) == Some(true);
            return yes.then_some(shown);
        }
        if let Some((fields, shown)) = conditioned('~') {
            let states = |field| {
                let no = self.at(shape, body, field).1 == Some(&Value::Bool(false));
                set(field) && !no
            };
            return (!fields.split(',').any(states)).then_some(shown);
        }
        let named = fields_of(within);
        let all = named.iter().all(|field| stands(field))
            && (!within.contains("{who}") || stands(WHO_FIELD));
        all.then_some(within)
    }

    /// What the row lacks while its `field` is not set, where that says whom or where it is for
    /// and nobody is known for it to fall on.
    fn must_say(&self, field: &str) -> Option<&'static str> {
        match field {
            WHO_FIELD if self.falls_on.is_none() => Some("someone it is for"),
            AT_FIELD if self.nowhere => Some("a spot"),
            _ => None,
        }
    }

    /// The shape and the value at `field` of `body`, a field of it or of a part of it: `a.b`.
    fn at<'v>(
        &self,
        shape: &'v Value,
        body: &'v Value,
        field: &str,
    ) -> (&'v Value, Option<&'v Value>)
    where
        'a: 'v,
    {
        let root = self.root;
        let mut shape = shape;
        let mut held = Some(body);
        for name in field.split('.') {
            shape = part_of(root, shape, name);
            held = held.and_then(|held| held.get(name));
        }
        (shape, held)
    }

    fn value(
        &mut self,
        (named, strong): (&str, bool),
        shape: &Value,
        body: &Value,
        under: &str,
        into: &mut Vec<Piece>,
    ) {
        let (named, unset) = named
            .split_once('|')
            .map_or((named, None), |(named, unset)| (named, Some(unset)));
        let (field, unit) = named
            .split_once(':')
            .map_or((named, None), |(field, unit)| (field, Some(unit)));
        if under.is_empty() {
            self.named
                .push(field.split('.').next().unwrap_or(field).to_owned());
        }
        let at = format!("{under}/{}", field.replace('.', "/"));
        let (held_shape, value) = self.at(shape, body, field);
        let value = value.filter(|held| !names_nothing(held));
        let Some(value) = value else {
            let must_say = self.must_say(field).filter(|_| under.is_empty());
            let falls_on = match unset {
                Some(unset) => unset == FALLS_ON,
                None => field == WHO_FIELD,
            };
            let (said, look) = match (unset, self.falls_on) {
                _ if must_say.is_some() => (NEEDED_BOX.to_owned(), Look::Needed),
                (_, Some(whom)) if falls_on => (whom.to_owned(), Look::Unset),
                (Some(unset), _) => (self.worded(field, unset), Look::Unset),
                (None, _) => (NEEDED_BOX.to_owned(), Look::Needed),
            };
            if must_say.is_some() {
                self.needs_whom = self.needs_whom.or(must_say);
            } else if look == Look::Needed && self.needs.is_none() {
                self.needs = Some(needed_words(self.root, field, held_shape));
            }
            into.push(Piece::Value {
                at,
                said,
                look,
                strong,
            });
            return;
        };
        let root = self.root;
        let of_share = AmountUnit::of_share(held_shape);
        let held_shape = schema::non_null(root, held_shape);
        match (
            HELD_AS
                .iter()
                .find(|(word, of, _)| *word == self.word && *of == field),
            value,
        ) {
            (Some((_, _, reads)), Value::Array(each)) => {
                let item = match schema::kind(root, held_shape) {
                    SchemaKind::Array(item) => item,
                    _ => &Value::Null,
                };
                for (place, one) in each.iter().enumerate() {
                    if place > 0 {
                        into.push(Piece::Words {
                            text: ", ".to_owned(),
                            strong: false,
                        });
                    }
                    self.lay(reads, item, one, &format!("{at}/{place}"), into);
                }
                return;
            }
            (Some((_, _, reads)), Value::Object(_)) => {
                self.lay(reads, held_shape, value, &at, into);
                return;
            }
            _ => {}
        }
        if let Value::Object(held) = value
            && let Some((key, inner)) = held.iter().next()
            && held.len() == 1
            && let Some((_, _, reads)) = HELD_AS
                .iter()
                .find(|(word, of, _)| *word == self.word && of == key)
        {
            let inner_shape = part_of(root, held_shape, key);
            self.lay(reads, inner_shape, inner, &format!("{at}/{key}"), into);
            return;
        }
        let counted = match unit {
            Some(ITS_UNIT) => Some(AmountUnit::of(body)),
            _ => of_share,
        };
        let (said, look) = match counted {
            Some(counted) => self.said(field, held_shape, &counted.said(value)),
            None => self.said(field, held_shape, value),
        };
        let unit = match counted {
            Some(AmountUnit::Points) => None,
            Some(AmountUnit::Percent) => Some(AmountUnit::Percent.title()),
            None => unit,
        };
        into.push(Piece::Value {
            at,
            said,
            look,
            strong,
        });
        if let Some(unit) = unit
            && !value.is_string()
        {
            into.push(Piece::Words {
                text: format!(" {unit}"),
                strong: false,
            });
        }
    }

    /// The word `held` of `field`, as a row says it.
    fn worded(&self, field: &str, held: &str) -> String {
        SAID_AS
            .iter()
            .find(|(word, of, written, _)| *word == self.word && *of == field && *written == held)
            .map_or_else(
                || held.replace('_', " "),
                |(_, _, _, said)| (*said).to_owned(),
            )
    }

    /// How `value`, of the shape `shape`, reads.
    fn said(&self, field: &str, shape: &Value, value: &Value) -> (String, Look) {
        let (project, root) = (self.project, self.root);
        let formula_typed = |value: &Value| {
            super::typed_as(project, value).unwrap_or_else(|| "a formula".to_owned())
        };
        let thing = |text: &str| {
            let table = schema::table_of(shape).or_else(|| {
                let named = table_of(text)?;
                among(root, shape)
                    .into_iter()
                    .find_map(schema::table_of)
                    .filter(|of| *of == named)
            })?;
            Some(forms::name_in(project, table, text))
        };
        match (held(root, shape), value) {
            (_, Value::String(text)) if schema::is_words(shape) => {
                let words = ScriptText::try_from(text.as_str())
                    .map_or_else(|_| text.clone(), |read| read.words());
                (words, Look::Plain)
            }
            (Held::Formula, value) => (formula_typed(value), Look::Formula),
            (Held::Mixed(_), Value::String(text)) => match thing(text) {
                Some(name) => (name, Look::Thing),
                None => (self.worded(field, text), Look::Plain),
            },
            (Held::Mixed(_), value) if !value.is_object() || formula::word_of(value).is_some() => {
                (formula_typed(value), Look::Formula)
            }
            (_, Value::String(text)) => match thing(text) {
                Some(name) => (name, Look::Thing),
                None if matches!(schema::kind(root, shape), SchemaKind::Text) => {
                    (text.clone(), Look::Plain)
                }
                None => (self.worded(field, text), Look::Plain),
            },
            (_, Value::Object(held))
                if !held.is_empty()
                    && held
                        .values()
                        .all(|one| !one.is_object() || formula::word_of(one).is_some())
                    && matches!(schema::kind(root, shape), SchemaKind::Map(_)) =>
            {
                (
                    held.keys().cloned().collect::<Vec<_>>().join(", "),
                    Look::Plain,
                )
            }
            (_, Value::Array(each)) => {
                let item = match schema::kind(root, shape) {
                    SchemaKind::Array(item) => schema::non_null(root, item),
                    _ => &Value::Null,
                };
                let said: Vec<String> = each
                    .iter()
                    .map(|one| self.said(field, item, one).0)
                    .collect();
                (said.join(", "), Look::Plain)
            }
            (_, value) => (forms::said_in(project, root, shape, value), Look::Plain),
        }
    }
}

/// The shape of the field `name` of what `shape` describes: one of its own, or of the alternative
/// that has it.
pub(crate) fn part_of<'v>(root: &'v Value, shape: &'v Value, name: &str) -> &'v Value {
    let shape = schema::non_null(root, shape);
    let own = schema::property(shape, name);
    if !own.is_null() {
        return own;
    }
    among(root, shape)
        .into_iter()
        .map(|one| schema::property(one, name))
        .find(|held| !held.is_null())
        .unwrap_or(&Value::Null)
}

/// Every alternative `shape` is one of, those of its alternatives among them.
fn among<'v>(root: &'v Value, shape: &'v Value) -> Vec<&'v Value> {
    let shape = schema::resolve(root, shape);
    let mut all = Vec::new();
    for one in schema::alternatives(shape) {
        let one = schema::resolve(root, one);
        if schema::alternatives(one).is_empty() {
            all.push(one);
        } else if !matches!(held(root, one), Held::Formula) {
            all.extend(among(root, one));
        }
    }
    all
}

/// Where the `<` whose words begin `rest` closes.
fn closing(rest: &str) -> usize {
    let mut depth = 0;
    for (at, c) in rest.char_indices() {
        match c {
            '<' => depth += 1,
            '>' if depth == 0 => return at,
            '>' => depth -= 1,
            _ => {}
        }
    }
    rest.len()
}

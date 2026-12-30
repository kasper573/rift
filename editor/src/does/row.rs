//! A node or a row that lasts as a sentence: how the game says it reads, with its values standing
//! in the sentence where the words name them.

use engine::core::content::table_of;
use engine::core::script::{RunnerKind, Says, Vocabulary};
use engine::systems::dialogue::text::ScriptText;
use serde_json::{Map, Value};
use ui::glyph::phosphor;

use super::boost::AmountUnit;
use super::{Held, held};
use crate::expression::{self, Itself};
use crate::forms;
use crate::project::Project;
use crate::schema::{self, SchemaKind};

/// Every step, trigger and row that lasts, each with its icon and what a new one holds.
const LOOKS: &[(&str, &str, &str)] = &[
    ("if", phosphor::GIT_BRANCH, "{}"),
    (
        "one_of",
        phosphor::DICE_FIVE,
        r#"[{"share":1},{"share":1}]"#,
    ),
    ("repeat", phosphor::REPEAT, r#"{"times":2}"#),
    ("wait", phosphor::HOURGLASS, r#"{"seconds":1}"#),
    ("keep", phosphor::TAG, "{}"),
    ("run", phosphor::PLAY_CIRCLE, "{}"),
    ("animate", phosphor::PERSON_SIMPLE_RUN, "{}"),
    ("pose", phosphor::PERSON_ARMS_SPREAD, r#"{"pose":"sit"}"#),
    ("hold_prop", phosphor::HAND_GRABBING, "{}"),
    ("stance", phosphor::PERSON, "{}"),
    ("change_look", phosphor::T_SHIRT, "{}"),
    ("open_look_change", phosphor::USER_SWITCH, "{}"),
    ("show", phosphor::SPARKLE, r#"{"play":{"effect":""}}"#),
    ("place", phosphor::CUBE, "{}"),
    ("send_to", phosphor::MAP_PIN, "{}"),
    ("enter_instance", phosphor::SPIRAL, "{}"),
    ("call_out", phosphor::MEGAPHONE, r#"{"text":""}"#),
    ("give_experience", phosphor::STAR, "{}"),
    ("damage", phosphor::SWORD, "{}"),
    ("heal", phosphor::HEART, r#"{"amount":"full"}"#),
    ("list_commands", phosphor::LIST_BULLETS, "{}"),
    ("teach_recipe", phosphor::BOOK_OPEN, "{}"),
    (
        "open_crafting",
        phosphor::HAMMER,
        r#"{"title":"","books":[]}"#,
    ),
    ("dialogue", phosphor::CHAT_TEXT, "{}"),
    ("show_item", phosphor::PACKAGE, "{}"),
    ("take", phosphor::BACKPACK, r#"{"items":[{"item":""}]}"#),
    ("give", phosphor::GIFT, "{}"),
    ("put_on", phosphor::COAT_HANGER, "{}"),
    ("take_off", phosphor::COAT_HANGER, "{}"),
    (
        "drop_loot",
        phosphor::TREASURE_CHEST,
        r#"{"items":[{"item":""}]}"#,
    ),
    ("clear_loot", phosphor::BROOM, "{}"),
    ("open_market", phosphor::SCALES, "{}"),
    ("remember", phosphor::BRAIN, "{}"),
    ("mount", phosphor::HORSE, "{}"),
    ("dismount", phosphor::PERSON_SIMPLE_WALK, "{}"),
    ("move", phosphor::ARROWS_OUT_CARDINAL, "{}"),
    ("notify", phosphor::BELL, "{}"),
    ("sound", phosphor::SPEAKER_HIGH, "{}"),
    ("face", phosphor::COMPASS, "{}"),
    ("attack", phosphor::CROSSHAIR, r#"{"priority":5}"#),
    ("walk_to", phosphor::FOOTPRINTS, r#"{"priority":5}"#),
    ("wander", phosphor::SHUFFLE, r#"{"priority":1}"#),
    (
        "set_attitude",
        phosphor::SMILEY_ANGRY,
        r#"{"attitude":"hostile"}"#,
    ),
    ("spawn", phosphor::PAW_PRINT, r#"{"spread":0}"#),
    ("despawn", phosphor::GHOST, "{}"),
    ("ask_for_items", phosphor::TRAY, r#"{"title":"","slots":1}"#),
    ("take_offered", phosphor::TRAY, "{}"),
    ("offer_quest", phosphor::FLAG, r#"{"asks":true}"#),
    ("hand_in", phosphor::FLAG_CHECKERED, "{}"),
    ("finish_task", phosphor::CHECK_SQUARE, "{}"),
    ("decide", phosphor::SIGNPOST, "{}"),
    ("fail_quest", phosphor::X_CIRCLE, "{}"),
    ("set_left", phosphor::LEAF, "{}"),
    ("strip_shield", phosphor::SHIELD_SLASH, r#"{"share":1}"#),
    ("open_shop", phosphor::STOREFRONT, "{}"),
    ("use_skill", phosphor::LIGHTNING, "{}"),
    ("use_skills", phosphor::LIGHTNING, "{}"),
    ("ask_skill_reset", phosphor::ARROW_COUNTER_CLOCKWISE, "{}"),
    ("reset_skills", phosphor::ARROW_COUNTER_CLOCKWISE, "{}"),
    ("wake", phosphor::SUN, "{}"),
    ("apply", phosphor::MAGIC_WAND, "{}"),
    ("remove", phosphor::ERASER, "{}"),
    ("when_run", phosphor::ARROW_BEND_DOWN_RIGHT, "{}"),
    ("when_started", phosphor::PLAY_CIRCLE, "{}"),
    ("when_entered", phosphor::SIGN_IN, "{}"),
    ("when_left", phosphor::SIGN_OUT, "{}"),
    ("when_time", phosphor::CLOCK, "{}"),
    ("when_told", phosphor::EAR, "{}"),
    ("when_levelled", phosphor::TREND_UP, "{}"),
    ("when_sent", phosphor::TERMINAL_WINDOW, "{}"),
    ("when_crafted", phosphor::HAMMER, "{}"),
    ("when_talked_to", phosphor::CHAT_TEXT, "{}"),
    ("when_used", phosphor::HAND_POINTING, "{}"),
    ("when_picked_up", phosphor::HAND_GRABBING, "{}"),
    ("when_near", phosphor::EYE, "{}"),
    ("when_attacked", phosphor::CROSSHAIR, "{}"),
    ("when_defeated", phosphor::SKULL, "{}"),
    ("when_died", phosphor::SKULL, "{}"),
    ("when_quest", phosphor::FLAG, "{}"),
    ("when_harvested", phosphor::PLANT, "{}"),
    ("when_traded", phosphor::COINS, "{}"),
    ("when_round_started", phosphor::PAW_PRINT, "{}"),
    ("when_round_cleared", phosphor::CHECK_CIRCLE, "{}"),
    ("when_ended", phosphor::STOP, "{}"),
    ("every", phosphor::TIMER, "{}"),
    ("when_hit", phosphor::SHIELD, "{}"),
    ("when_hitting", phosphor::SWORD, "{}"),
    ("when_using_skill", phosphor::LIGHTNING, "{}"),
    ("shield", phosphor::SHIELD, "{}"),
    ("boost", phosphor::TREND_UP, r#"{"stat":"max_health"}"#),
    ("resist", phosphor::SHIELD_CHECK, "{}"),
    ("empower", phosphor::BARBELL, "{}"),
    ("ward", phosphor::SHIELD_PLUS, "{}"),
    ("ban", phosphor::PROHIBIT, r#"{"acts":["move"]}"#),
    ("exempt", phosphor::GHOST, r#"{"from":["displacement"]}"#),
    ("perceive", phosphor::EYE, "{}"),
    ("conceal", phosphor::EYE_SLASH, "{}"),
];

/// The value of a step that can be as strong as the skill whose step it is, and what is typed for
/// that.
pub const STRONG_AS_ITS_SKILL: (&str, &str, &str) = ("apply", "power", "power");
/// The step that gives a status, with the fields that name it and say for how long, and the one
/// that takes it off, with where it names it.
pub const GIVES: (&str, &str, &str) = ("apply", "status", "for");
pub const TAKES_OFF: (&str, &str, &str) = ("remove", "statuses", "status");
/// The field in which a step that is done to someone says to whom.
pub const WHOM: &str = "who";
/// The row that boosts a stat, whose amount is counted in points or in percent.
pub const BOOSTS: &str = "boost";
/// The step whose sentence says what it comes to, and the value of it that does.
pub const COMES_TO: (&str, &str) = ("damage", "amount");
/// The step that keeps a value, and its field that says it is kept for good.
pub const KEEPS_FOR_GOOD: (&str, &str) = ("keep", "for_good");
/// The step that says a line and holds its answers.
pub const SAYS: &str = "dialogue";
/// The step that goes one way only while a condition holds.
pub const BRANCHES_ON: &str = "if";
/// The steps that offer a quest and take it back.
pub const OFFERS: &str = "offer_quest";
pub const HANDS_IN: &str = "hand_in";
/// The step that goes one of its ways by chance, and the field of a way that says how likely.
pub const BY_CHANCE: &str = "one_of";
pub const SHARE: &str = "share";
/// The fields of what says a line that its node shows whether or not it is picked.
pub const SAID_IN_NODE: [&str; 2] = ["text", "answers"];
/// The steps whose nodes only say which way the script goes.
pub const ORDERS: [&str; 4] = [BRANCHES_ON, BY_CHANCE, "repeat", "run"];
/// The triggers of a routine a creature fights from, the one among them that only answers an
/// attack, the step that has it use its skills, the one that attacks, and the one that says how
/// it stands to players with the field that says so.
pub const FIGHTS_FROM: &[&str] = &["when_started", ANSWERS_ATTACKS, "when_near"];
pub const ANSWERS_ATTACKS: &str = "when_attacked";
pub const USES_SKILLS: &str = "use_skills";
pub const ATTACKS: &str = "attack";
pub const ATTITUDE: (&str, &str) = ("set_attitude", "attitude");
/// The trigger of what a skill or an item does as it is used.
pub const USED: &str = "when_used";
/// The trigger of a talk.
pub const TALK: &str = "when_talked_to";

/// The fields the words above name, each by the word of what holds it: for whoever checks that
/// every one of them is a field its kind has.
pub fn fields_named() -> Vec<(&'static str, String)> {
    let (gives, status, lasts) = GIVES;
    let (takes, statuses, one) = TAKES_OFF;
    vec![
        (STRONG_AS_ITS_SKILL.0, STRONG_AS_ITS_SKILL.1.to_owned()),
        (gives, status.to_owned()),
        (gives, WHOM.to_owned()),
        (gives, lasts.to_owned()),
        (takes, format!("{statuses}.{one}")),
        (takes, WHOM.to_owned()),
        (COMES_TO.0, COMES_TO.1.to_owned()),
        (KEEPS_FOR_GOOD.0, KEEPS_FOR_GOOD.1.to_owned()),
        (ATTITUDE.0, ATTITUDE.1.to_owned()),
        (SAYS, SAID_IN_NODE[0].to_owned()),
        (SAYS, SAID_IN_NODE[1].to_owned()),
    ]
}

/// The icon of the step, the trigger or the row that lasts written with `word`.
pub fn icon(word: &str) -> &'static str {
    let look = LOOKS.iter().find(|(of, ..)| *of == word);
    look.map_or(phosphor::QUESTION, |(_, icon, _)| *icon)
}

/// A new step, trigger or row that lasts written with `word`, under that word.
pub fn fresh(word: &str) -> Option<Value> {
    let (word, _, starts) = LOOKS.iter().find(|(of, ..)| *of == word)?;
    let body = serde_json::from_str(starts).ok()?;
    Some(one_key(word, body))
}

pub(super) fn one_key(word: &str, body: Value) -> Value {
    Value::Object(Map::from_iter([(word.to_owned(), body)]))
}

/// What the game says of the step, the trigger or the row that lasts written with `word`.
pub(crate) fn says(word: &str) -> Option<Says> {
    let known = Vocabulary::get();
    if known.step_names().any(|step| step == word) {
        Some(known.step_says(word))
    } else if known.trigger_names().any(|trigger| trigger == word) {
        Some(known.trigger_says(word))
    } else if known.row_names().any(|row| row == word) {
        Some(known.row_says(word))
    } else {
        None
    }
}

/// The step or the row that lasts written with `word` that comes down to one number: the field
/// that is it, and how it reads without it.
pub(crate) fn counted(word: &str) -> Option<engine::core::script::Counted> {
    says(word)?.counted
}

/// The fields the sentence `reads` names.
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

/// A node or a row laid out: its sentence, and what stands at its right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub pieces: Vec<Piece>,
    pub beside: Vec<Piece>,
}

impl Laid {
    pub fn plain(words: impl Into<String>) -> Laid {
        Laid {
            pieces: vec![Piece::Words {
                text: words.into(),
                strong: false,
            }],
            beside: Vec::new(),
        }
    }

    /// The row as plain words.
    pub fn words(&self) -> String {
        words_of(&self.pieces)
    }
}

fn words_of(pieces: &[Piece]) -> String {
    let said = pieces.iter().map(|piece| match piece {
        Piece::Words { text, .. } => text.as_str(),
        Piece::Value { said, .. } => said.as_str(),
    });
    said.collect()
}

const BESIDE: &str = ";;";
/// Stands in a sentence for the thing itself, which does what names nobody.
const ITSELF: &str = "@";
/// The unit of a value whose row says what it is counted in.
const ITS_UNIT: &str = "unit";
const NEEDED_BOX: &str = "[   ]";

/// Lays what is written with `word` out as its sentence, `body` being what it holds, `shape` what
/// its type says it holds and `owner` whose it is, where that is known. `root` is what holds the
/// shapes it is made of.
pub(crate) fn lay(
    project: &Project,
    root: &Value,
    word: &str,
    (shape, body): (&Value, &Value),
    owner: Option<RunnerKind>,
) -> Laid {
    let Some(says) = says(word) else {
        return Laid::default();
    };
    let laying = Laying::of(project, root, says, owner);
    let reads = says.reads_on(owner);
    let (reads, beside) = reads.split_once(BESIDE).unwrap_or((reads, ""));
    let mut laid = Laid::default();
    laying.lay(reads, shape, body, "", &mut laid.pieces);
    laying.lay(beside, shape, body, "", &mut laid.beside);
    laid
}

/// Lays `part`, one of the things the field `field` of what is written with `word` lists, out as
/// the game says one reads there. What is itself a list has no field.
pub(crate) fn lay_part(
    project: &Project,
    root: &Value,
    (word, field): (&str, &str),
    (shape, part): (&Value, &Value),
    owner: Option<RunnerKind>,
) -> Laid {
    let mut laid = Laid::default();
    if let Some(says) = says(word)
        && let Some(reads) = part_reads(&says, field)
    {
        let laying = Laying::of(project, root, says, owner);
        laying.lay(reads, shape, part, "", &mut laid.pieces);
    }
    laid
}

/// What is written with `word` and holds `body`, of the shape `shape`, laid out by what it is
/// called without the number it comes down to.
pub(super) fn counted_said(
    project: &Project,
    root: &Value,
    word: &str,
    (shape, body): (&Value, &Value),
    owner: Option<RunnerKind>,
) -> Laid {
    let mut laid = Laid::default();
    if let Some(says) = says(word)
        && let Some(counted) = says.counted
    {
        let laying = Laying::of(project, root, says, owner);
        laying.lay(counted.reads, shape, body, "", &mut laid.pieces);
    }
    laid
}

/// How `value`, of the shape `shape`, reads in the field `field` of a row written with `word`.
pub(super) fn value_said(
    project: &Project,
    root: &Value,
    (word, field): (&str, &str),
    (shape, value): (&Value, &Value),
    owner: Option<RunnerKind>,
) -> String {
    let shape = schema::non_null(root, shape);
    says(word).map_or_else(String::new, |says| {
        let laying = Laying::of(project, root, says, owner);
        laying.said(field, shape, value).0
    })
}

/// Whether `body`, of the shape `shape`, states every value it can't be without.
pub(super) fn is_whole(root: &Value, shape: &Value, body: &Value) -> bool {
    let stated = |field: &str| body.get(field).is_some_and(|held| !names_nothing(held));
    let shape = schema::non_null(root, shape);
    schema::required(shape).into_iter().all(stated)
}

fn names_nothing(value: &Value) -> bool {
    value.is_null() || value.as_str() == Some("")
}

fn part_reads(says: &Says, field: &str) -> Option<&'static str> {
    let part = says.parts.iter().find(|(of, _)| *of == field);
    part.map(|(_, reads)| *reads)
}

struct Laying<'a> {
    project: &'a Project,
    root: &'a Value,
    says: Says,
    itself: Itself,
}

impl<'a> Laying<'a> {
    fn of(
        project: &'a Project,
        root: &'a Value,
        says: Says,
        owner: Option<RunnerKind>,
    ) -> Laying<'a> {
        Laying {
            project,
            root,
            says,
            itself: Itself::of(owner),
        }
    }

    /// Lays `reads` out over `body`, which stands at `under` within the row.
    fn lay(&self, reads: &str, shape: &Value, body: &Value, under: &str, into: &mut Vec<Piece>) {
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
        fields_of(within)
            .iter()
            .all(|field| set(field))
            .then_some(within)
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
        &self,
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
        let at = format!("{under}/{}", field.replace('.', "/"));
        let (held_shape, value) = self.at(shape, body, field);
        let value = value.filter(|held| !names_nothing(held));
        let Some(value) = value else {
            let is_itself = match unset {
                Some(unset) => unset == ITSELF,
                None => false,
            };
            let (said, look) = match (unset, self.itself.word()) {
                (Some(_), Some(itself)) if is_itself => (itself.to_owned(), Look::Unset),
                (Some(unset), _) if !is_itself => (self.worded(field, unset), Look::Unset),
                _ => (NEEDED_BOX.to_owned(), Look::Needed),
            };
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
        match (part_reads(&self.says, field), value) {
            (Some(reads), Value::Array(each)) => {
                let item = match schema::kind(root, held_shape) {
                    SchemaKind::Array(item) => item,
                    _ => &Value::Null,
                };
                for (place, one) in each.iter().enumerate() {
                    apart(place, into);
                    self.lay(reads, item, one, &format!("{at}/{place}"), into);
                }
                return;
            }
            (Some(reads), Value::Object(_)) => {
                self.lay(reads, held_shape, value, &at, into);
                return;
            }
            _ => {}
        }
        if self.lay_kind(held_shape, value, &at, into) {
            return;
        }
        if let Value::Array(each) = value
            && let SchemaKind::Array(item) = schema::kind(root, held_shape)
            && each.iter().any(|one| self.reads_as_kind(one).is_some())
        {
            for (place, one) in each.iter().enumerate() {
                apart(place, into);
                let at = format!("{at}/{place}");
                if !self.lay_kind(item, one, &at, into) {
                    let (said, look) = self.said(field, schema::non_null(root, item), one);
                    into.push(Piece::Value {
                        at,
                        said,
                        look,
                        strong,
                    });
                }
            }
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

    fn reads_as_kind<'v>(&self, value: &'v Value) -> Option<(&'static str, &'v str, &'v Value)> {
        let (key, inner) = only_entry(value)?;
        Some((part_reads(&self.says, key)?, key, inner))
    }

    fn lay_kind(&self, shape: &Value, value: &Value, at: &str, into: &mut Vec<Piece>) -> bool {
        let Some((reads, key, inner)) = self.reads_as_kind(value) else {
            return false;
        };
        let inner_shape = part_of(self.root, shape, key);
        self.lay(reads, inner_shape, inner, &format!("{at}/{key}"), into);
        true
    }

    /// The word `held` of `field`, as a row says it.
    fn worded(&self, field: &str, held: &str) -> String {
        let words = self.says.words.iter();
        let mut said = words.filter(|(of, written, _)| *of == field && *written == held);
        said.next()
            .map_or_else(|| held.replace('_', " "), |(_, _, said)| (*said).to_owned())
    }

    /// How `value`, of the shape `shape`, reads.
    fn said(&self, field: &str, shape: &Value, value: &Value) -> (String, Look) {
        let (project, root) = (self.project, self.root);
        let formula_typed = |value: &Value| {
            super::typed_as(project, value, self.itself)
                .unwrap_or_else(|| "an expression".to_owned())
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
                let text = project.reader().scope().read_text(text);
                let words = ScriptText::try_from(text.as_str())
                    .map_or_else(|_| text.clone(), |read| read.words());
                (words, Look::Plain)
            }
            (Held::Formula, value) => (formula_typed(value), Look::Formula),
            (Held::Mixed(_), Value::String(text)) => match thing(text) {
                Some(name) => (name, Look::Thing),
                None => (self.worded(field, text), Look::Plain),
            },
            (Held::Mixed(_), value)
                if !value.is_object() || expression::word_of(value).is_some() =>
            {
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
                        .all(|one| !one.is_object() || expression::word_of(one).is_some())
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

fn apart(place: usize, into: &mut Vec<Piece>) {
    if place > 0 {
        into.push(Piece::Words {
            text: ", ".to_owned(),
            strong: false,
        });
    }
}

fn only_entry(value: &Value) -> Option<(&str, &Value)> {
    let held = value.as_object().filter(|held| held.len() == 1)?;
    held.iter().next().map(|(key, inner)| (key.as_str(), inner))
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

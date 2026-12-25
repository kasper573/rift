//! A formula as one typed line: `damage(me) * power`. The line is read into the tree a file holds
//! and written back from it, a word that asks of someone naming them in brackets, and the words
//! that fit are offered as it is typed.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{ContentFile, SchemaMark, name_of};
use engine::core::script::{Formula, Takes, VariableType, Vocabulary};
use serde_json::{Map, Value};
use winnow::ascii::multispace0;
use winnow::combinator::{alt, delimited, eof, fail, opt};
use winnow::stream::{Location, Stream};
use winnow::token::{one_of, take_while};
use winnow::{LocatingSlice, ModalResult, Parser};

use super::row::Known;
use crate::schema::{self, SchemaKind};

/// What a line is typed among.
pub struct Names<'a> {
    /// What files name the things of a kind by: the paths of its files, or the words of its rows.
    pub things: &'a dyn Fn(&str) -> Vec<String>,
    /// The names kept where the line stands, when they are known: any name passes while not.
    pub kept: Option<Vec<String>>,
    /// What is typed or filled in for whatever the line belongs to.
    pub inputs: Vec<InputName>,
    /// The game's times of day.
    pub times: Vec<String>,
    pub known: Known,
}

/// An input of a command or a routine, as its steps read it.
#[derive(Clone, Debug)]
pub struct InputName {
    pub name: String,
    pub takes: Takes,
}

impl InputName {
    /// Whether it is filled with a thing of `table`, and so stands wherever a step takes one.
    pub fn names_one_of(&self, table: &str) -> bool {
        match self.takes.ty() {
            VariableType::Audio => table == SfxDef::TABLE,
            _ => self.takes.table() == Some(table),
        }
    }

    fn names_someone(&self) -> bool {
        matches!(
            self.takes.ty(),
            VariableType::LocalPlayer | VariableType::GlobalPlayer
        )
    }

    fn offer(&self) -> Offer {
        Offer {
            text: self.name.clone(),
            means: "What was typed or filled in".to_owned(),
        }
    }
}

/// Why a line doesn't read, and the stretch of it that is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrong {
    pub at: Range<usize>,
    pub said: String,
    /// What could stand there instead.
    pub nearest: Option<String>,
}

/// The tree `line` is, as a file holds it.
pub fn read(line: &str, names: &Names) -> Result<Value, Wrong> {
    let typed = parse(line)?;
    Reading {
        names,
        words: Words::get(),
    }
    .value(&typed)
}

/// The tree that reads the input `name` and nothing else.
pub(crate) fn input_named(name: &str) -> Value {
    Words::get().named(INPUT, name).unwrap_or_default()
}

/// The line `tree` is typed as, where every word of it is one the line knows.
pub fn typed(tree: &Value, names: &Names) -> Option<String> {
    let mut line = String::new();
    Writing {
        names,
        words: Words::get(),
    }
    .write(tree, LOOSEST, &mut line)?;
    Some(line)
}

/// A way to go on at the caret: what stands in place of the stretch being typed, and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub text: String,
    pub means: String,
}

/// The ways to go on at `caret`, a byte of `line`, and the stretch each would replace.
pub fn offers(line: &str, caret: usize, names: &Names) -> (Range<usize>, Vec<Offer>) {
    let before = &line[..caret.min(line.len())];
    let begins = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(before.len(), |(at, _)| at);
    let stretch = begins..before.len();
    let begun = before[begins..].to_lowercase();
    let words = Words::get();
    let asked = asked_at(&before[..begins], words, names.known);
    // Where anything could be typed, nothing begun names nothing to go on with.
    if begun.is_empty() && matches!(asked, Asked::Anything) {
        return (stretch, Vec::new());
    }
    let anywhere = matches!(asked, Asked::Anything);
    let mut offered = match asked {
        Asked::Said(said) => said
            .into_iter()
            .map(|word| Offer {
                text: word,
                means: String::new(),
            })
            .collect(),
        Asked::Thing { table, or_input } => {
            let inputs = names.inputs.iter();
            let inputs = inputs.filter(|input| or_input && input.names_one_of(&table));
            let things = (names.things)(&table);
            let things = things.iter().map(|key| Offer {
                text: thing_typed(names, &table, key),
                means: crate::lists::one_of_kind(&table),
            });
            inputs.map(InputName::offer).chain(things).collect()
        }
        Asked::Someone => {
            let mut offered = people(names);
            if !begun.is_empty() {
                let others = anything(words, names).into_iter();
                let new = |other: &Offer| !offered.iter().any(|known| known.text == other.text);
                let others: Vec<Offer> = others.filter(new).collect();
                offered.extend(others);
            }
            offered
        }
        Asked::Anything => anything(words, names),
        Asked::Around => vec![Offer {
            text: format!("from {THERE})"),
            means: "Around the middle of the ground they live on".to_owned(),
        }],
        Asked::Time => {
            let offer = |time: &String| Offer {
                text: name_typed(time),
                means: "A time of day".to_owned(),
            };
            names.times.iter().map(offer).collect()
        }
    };
    offered.retain(|offer| {
        let asks_by_name = offer.text.trim_start_matches('"');
        asks_by_name.to_lowercase().starts_with(&begun) && offer.text != begun
    });
    if anywhere {
        let begins = |time: &&String| time.to_lowercase().starts_with(&begun);
        offered.extend(names.times.iter().filter(begins).map(|time| Offer {
            text: during(time),
            means: "While it is that time of day".to_owned(),
        }));
    }
    offered.truncate(MOST_OFFERS);
    (stretch, offered)
}

/// The ways to say whom or where a step is for, where nobody is known for it to fall on.
pub fn whom_offers() -> Vec<Offer> {
    let offered = [THERE, EVERYONE].into_iter().filter_map(|word| {
        let shape = Words::get().shape(word)?;
        let among = match shape.form {
            Form::Bare => String::new(),
            _ => "(characters, ".to_owned(),
        };
        Some(Offer {
            text: format!("{word}{among}"),
            means: shape.means.to_owned(),
        })
    });
    offered.collect()
}

const MOST_OFFERS: usize = 9;

/// How a word is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// By its name alone.
    Bare,
    /// By its name and what it takes in brackets, the one it asks of first where it asks of
    /// someone; what is `keyed` goes by its name inside them: `from them`.
    Call {
        takes: &'static [&'static str],
        keyed: &'static [&'static str],
    },
    /// As a call, or by its name alone where it takes nothing, then `is` and a word of the field.
    Is {
        takes: &'static [&'static str],
        is: &'static str,
    },
    /// Between its two values.
    Sign {
        binds: u8,
        a: &'static str,
        b: &'static str,
    },
    /// Between each two of its list.
    Joined {
        binds: u8,
        of: &'static str,
    },
    Not {
        of: &'static str,
    },
    /// By a word of the field, and whom it asks of in brackets.
    Stat {
        field: &'static str,
    },
    /// By a word of the field alone.
    Own {
        field: &'static str,
    },
    /// By the name the field holds.
    Named {
        field: &'static str,
    },
    /// How many of a formula's, or of the statuses someone carries.
    Count {
        of: &'static str,
        statuses: &'static str,
    },
    /// Never typed: the brackets of the word it holds say whom.
    About {
        who: &'static str,
        value: &'static str,
    },
}

struct Shape {
    word: &'static str,
    form: Form,
    means: &'static str,
}

const fn bare(word: &'static str, means: &'static str) -> Shape {
    Shape {
        word,
        form: Form::Bare,
        means,
    }
}

const fn call(word: &'static str, takes: &'static [&'static str], means: &'static str) -> Shape {
    keyed(word, takes, &[], means)
}

const fn keyed(
    word: &'static str,
    takes: &'static [&'static str],
    keyed: &'static [&'static str],
    means: &'static str,
) -> Shape {
    Shape {
        word,
        form: Form::Call { takes, keyed },
        means,
    }
}

const fn sign(word: &'static str, binds: u8, means: &'static str) -> Shape {
    Shape {
        word,
        form: Form::Sign {
            binds,
            a: "a",
            b: "b",
        },
        means,
    }
}

const LOOSEST: u8 = 0;
const OR: u8 = 1;
const AND: u8 = 2;
const NOT: u8 = 3;
const COMPARED: u8 = 4;
const SUMMED: u8 = 5;
const MULTIPLIED: u8 = 6;

/// Every word of a formula, by how it is typed and what it gives.
const SHAPES: &[Shape] = &[
    bare(ME.0, ME.1),
    bare(THEM.0, THEM.1),
    bare("each", "The one being moved"),
    bare("my_target", "Whom it is fighting"),
    bare("aim", "The spot the skill is aimed at"),
    bare("area", "The skill's area as it is laid"),
    bare(THERE, "The middle of the ground they live on"),
    bare("unseen", "Whether the skill was used from concealment"),
    bare("harm", "The health a blow took, with the part shields took"),
    bare("absorbed", "The part of a blow shields took"),
    bare("goods", "The item traded, crafted, harvested or picked up"),
    bare("how_many", "How many of those goods"),
    bare("hour", "The hour of the day"),
    bare("wind", "From 0, calm, to 1, a gale"),
    bare("clouds", "How much of the sky they cover, 0 to 1"),
    Shape {
        word: "about",
        form: Form::About {
            who: "who",
            value: "value",
        },
        means: "",
    },
    Shape {
        word: "kept",
        form: Form::Named { field: "kept" },
        means: "A value kept above",
    },
    Shape {
        word: INPUT,
        form: Form::Named { field: "input" },
        means: "What was typed or filled in",
    },
    Shape {
        word: "own",
        form: Form::Own { field: "own" },
        means: "The thing's own number at its rank",
    },
    Shape {
        word: "stat",
        form: Form::Stat { field: "stat" },
        means: "A stat of theirs",
    },
    Shape {
        word: "count",
        form: Form::Count {
            of: "of",
            statuses: "statuses",
        },
        means: "How many there are, or how many statuses they carry",
    },
    Shape {
        word: "why",
        form: Form::Is {
            takes: &[],
            is: "is",
        },
        means: "Why the step above failed",
    },
    Shape {
        word: "blow",
        form: Form::Is {
            takes: &[],
            is: "is",
        },
        means: "What dealt the blow",
    },
    Shape {
        word: "quest",
        form: Form::Is {
            takes: &["quest"],
            is: "is",
        },
        means: "Where they stand with a quest",
    },
    Shape {
        word: "not",
        form: Form::Not { of: "of" },
        means: "Holds when what follows doesn't",
    },
    Shape {
        word: "and",
        form: Form::Joined {
            binds: AND,
            of: "of",
        },
        means: "Both hold",
    },
    Shape {
        word: "or",
        form: Form::Joined {
            binds: OR,
            of: "of",
        },
        means: "Either holds",
    },
    sign("==", COMPARED, "Equal"),
    sign("!=", COMPARED, "Not equal"),
    sign("<", COMPARED, "Less than"),
    sign("<=", COMPARED, "At most"),
    sign(">", COMPARED, "More than"),
    sign(">=", COMPARED, "At least"),
    sign("+", SUMMED, "Added"),
    sign("-", SUMMED, "Taken off"),
    sign("*", MULTIPLIED, "Times"),
    sign("/", MULTIPLIED, "Divided by"),
    keyed("min", &["a", "b"], &[], "The smaller of two"),
    keyed("max", &["a", "b"], &[], "The larger of two"),
    keyed("round", &["of"], &[], "The nearest whole number"),
    keyed("during", &["time"], &[], "Whether it is that time of day"),
    keyed(
        "time_share",
        &["time"],
        &[],
        "How much of that time has come, 0 to 1",
    ),
    keyed("loot", &["item", "within"], &["from"], "How many lie there"),
    keyed(
        "resources",
        &["kind", "within"],
        &["from"],
        "The things to harvest near",
    ),
    keyed(
        "offered",
        &["item"],
        &[],
        "How many were handed over in this talk",
    ),
    keyed("present", &["value"], &[], "Whether there is one"),
    keyed("distance", &["to"], &[], "Metres from me"),
    keyed(
        "nearest",
        &["among", "within"],
        &["npc"],
        "The nearest of them",
    ),
    keyed(
        EVERYONE,
        &["among", "within"],
        &["from", "npc"],
        "All of them near",
    ),
    keyed("spot", &["of"], &[], "Where they stand"),
    keyed(
        "offset",
        &["from", "toward", "by"],
        &["turned"],
        "A spot so far from another",
    ),
    keyed(
        "clear_line",
        &["from", "to"],
        &[],
        "Whether nothing stands between the two",
    ),
    call(
        "inside",
        &["place"],
        "Whether they stand in a place or an area",
    ),
    call("knows_area", &["area"], "Whether they have been to an area"),
    call("rain", &[], "How hard it rains on them, 0 to 1"),
    call("carries", &["item"], "How many of an item they carry"),
    call("wears", &["item"], "Whether they wear an item"),
    call("free_slots", &[], "The empty slots of their bag"),
    call(
        "task_done",
        &["quest", "task"],
        "Whether they did a task of a quest",
    ),
    call(
        "resets_in",
        &["quest"],
        "Seconds until they can do a quest again",
    ),
    call(
        "knows_recipe",
        &["book", "recipe"],
        "Whether they know a recipe",
    ),
    call("rank", &["skill"], "Their rank in a skill"),
    call("giver", &["status"], "Who put the status on them"),
    call("has_status", &["statuses"], "Whether they carry a status"),
    call("riding", &[], "Whether they ride"),
    call("level", &[], "Their level"),
    call("is_class", &["class"], "Whether they are of a class"),
    call("spent_points", &[], "The skill points they spent"),
    call("remembers", &["memory"], "What the game remembers of them"),
    call(
        "remembered_within",
        &["memory", "seconds"],
        "Whether a memory of them is so young",
    ),
    call("in_combat", &[], "Whether they fight"),
    call("hostile", &[], "Whether they are hostile"),
    call("is_npc", &[], "Whether they are a creature"),
    call("walking", &[], "Whether they walk"),
    call("in_instance", &[], "Whether they are in an instance"),
    call("in_party", &[], "Whether they are in a party"),
];

/// How the words of an `is` are said on a line, where that is not the word a file holds.
const SAID_AS: &[(&str, &str, &str)] = &[
    ("quest", "active", "on it"),
    ("quest", "cooling", "done for today"),
];

const INPUT: &str = "input";
const IS: &str = "is";
const YES: &str = "yes";
const NO: &str = "no";

/// The words by name, each with the shape a file holds it in.
struct Words {
    root: &'static Value,
    /// The shape of a formula itself, which a word that holds another refers to.
    whole: &'static Value,
    /// The field every word says its name in.
    tag: String,
    known: HashMap<&'static str, (&'static Shape, &'static Value)>,
}

impl Words {
    fn get() -> &'static Words {
        static WORDS: LazyLock<Words> = LazyLock::new(|| {
            let root = schema::of_type::<Formula>();
            let held = schema::tagged_variants(root, root);
            let tag = held
                .first()
                .map(|variant| variant.field.clone())
                .unwrap_or_default();
            let known = SHAPES
                .iter()
                .filter_map(|shape| {
                    let variant = held.iter().find(|variant| variant.tag == shape.word)?;
                    Some((shape.word, (shape, variant.schema)))
                })
                .collect();
            Words {
                root,
                whole: schema::resolve(root, root),
                tag,
                known,
            }
        });
        &WORDS
    }

    fn shape(&self, word: &str) -> Option<&'static Shape> {
        self.known.get(word).map(|(shape, _)| *shape)
    }

    fn field(&self, word: &str, field: &str) -> &'static Value {
        self.known
            .get(word)
            .map_or(&Value::Null, |(_, held)| schema::property(held, field))
    }

    /// The tree of `word`, one typed by the name it holds, holding `name`.
    fn named(&self, word: &str, name: &str) -> Option<Value> {
        let Form::Named { field } = self.shape(word)?.form else {
            return None;
        };
        let mut held = Map::new();
        held.insert(self.tag.clone(), Value::from(word));
        held.insert(field.to_owned(), Value::from(name));
        Some(Value::Object(held))
    }

    fn needed(&self, word: &str, field: &str) -> bool {
        self.known
            .get(word)
            .is_some_and(|(_, held)| schema::required(held).contains(&field))
    }

    /// Whether a value of the shape `shape` may be a formula beside what else it may be.
    fn may_be_worked_out(&self, shape: &Value) -> bool {
        let mut among = schema::alternatives(shape).iter();
        among.any(|one| std::ptr::eq(schema::resolve(self.root, one), self.whole))
    }

    /// The words a field of a word is one of.
    fn said(&self, word: &str, field: &str) -> Vec<String> {
        match schema::kind(self.root, self.field(word, field)) {
            SchemaKind::Enum(said) => said,
            _ => Vec::new(),
        }
    }

    /// The shape typed by a word of one of its fields: a stat, or a number of the thing's own.
    fn by_field(&self, typed: &str, stat: bool) -> Option<(&'static Shape, &'static str)> {
        SHAPES.iter().find_map(|shape| {
            let field = match shape.form {
                Form::Stat { field } if stat => field,
                Form::Own { field } if !stat => field,
                _ => return None,
            };
            let said = self.said(shape.word, field);
            said.iter()
                .any(|said| said == typed)
                .then_some((shape, field))
        })
    }

    fn every_typed(&self) -> Vec<String> {
        let mut typed = Vec::new();
        for shape in SHAPES {
            match shape.form {
                Form::Stat { field } | Form::Own { field } => {
                    typed.extend(self.said(shape.word, field));
                }
                Form::Bare | Form::Call { .. } | Form::Is { .. } | Form::Count { .. } => {
                    typed.push(shape.word.to_owned());
                }
                Form::Not { .. } | Form::Joined { .. } => typed.push(shape.word.to_owned()),
                Form::Sign { .. } | Form::Named { .. } | Form::About { .. } => {}
            }
        }
        typed
    }
}

/// A stretch of a line and what was read there.
#[derive(Clone, Debug, PartialEq)]
struct At<T> {
    node: T,
    at: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
enum Typed {
    Number(f64),
    Text(String),
    Name(String),
    Call(At<String>, Vec<Arg>),
    Not(Box<At<Typed>>),
    Minus(Box<At<Typed>>),
    Pair(&'static str, Box<At<Typed>>, Box<At<Typed>>),
    Is(Box<At<Typed>>, At<String>),
    Group(Box<At<Typed>>),
}

#[derive(Clone, Debug, PartialEq)]
struct Arg {
    key: Option<At<String>>,
    value: At<Typed>,
}

type Line<'a> = LocatingSlice<&'a str>;

fn parse(line: &str) -> Result<At<Typed>, Wrong> {
    let mut whole = (either, space, eof).map(|(typed, (), _)| typed);
    whole.parse(LocatingSlice::new(line)).map_err(|error| {
        let from = error.offset().min(line.len());
        let rest = &line[from..];
        let stretch = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(rest.len(), |(at, _)| at)
            .max(rest.chars().next().map_or(0, char::len_utf8));
        if rest.trim().is_empty() {
            let last = line.trim_end().len();
            Wrong {
                at: last.saturating_sub(1)..last.max(1).min(line.len()),
                said: "Something is missing at the end".to_owned(),
                nearest: None,
            }
        } else {
            Wrong {
                at: from..from + stretch,
                said: format!("{} doesn't fit here", &rest[..stretch]),
                nearest: None,
            }
        }
    })
}

fn space(line: &mut Line<'_>) -> ModalResult<()> {
    multispace0.void().parse_next(line)
}

fn name(line: &mut Line<'_>) -> ModalResult<At<String>> {
    space(line)?;
    let from = line.current_token_start();
    let word = (
        one_of(|c: char| c.is_alphabetic() || c == '_'),
        take_while(0.., |c: char| c.is_alphanumeric() || c == '_'),
    )
        .take()
        .parse_next(line)?;
    Ok(At {
        node: word.to_owned(),
        at: from..line.previous_token_end(),
    })
}

/// The word `word` and no other, nothing taken where another stands.
fn keyword(line: &mut Line<'_>, word: &str) -> ModalResult<Range<usize>> {
    let before = line.checkpoint();
    match name(line) {
        Ok(found) if found.node == word => Ok(found.at),
        _ => {
            line.reset(&before);
            fail.parse_next(line)
        }
    }
}

fn sign_among(line: &mut Line<'_>, signs: &[&'static str]) -> ModalResult<&'static str> {
    let before = line.checkpoint();
    space(line)?;
    let found: ModalResult<&str> = alt((
        alt(("==", "!=", "<=", ">=", "≤", "≥", "≠")),
        alt(("<", ">", "+", "-", "*", "/")),
    ))
    .parse_next(line);
    let written = found.ok().map(|sign| match sign {
        "≤" => "<=",
        "≥" => ">=",
        "≠" => "!=",
        sign => sign,
    });
    match written.and_then(|sign| signs.iter().find(|known| **known == sign)) {
        Some(sign) => Ok(*sign),
        None => {
            line.reset(&before);
            fail.parse_next(line)
        }
    }
}

fn pair(sign: &'static str, a: At<Typed>, b: At<Typed>) -> At<Typed> {
    At {
        at: a.at.start..b.at.end,
        node: Typed::Pair(sign, Box::new(a), Box::new(b)),
    }
}

fn either(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = both(line)?;
    while keyword(line, "or").is_ok() {
        left = pair("or", left, both(line)?);
    }
    Ok(left)
}

fn both(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = negated(line)?;
    while keyword(line, "and").is_ok() {
        left = pair("and", left, negated(line)?);
    }
    Ok(left)
}

fn negated(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    match keyword(line, "not") {
        Ok(not) => {
            let of = negated(line)?;
            Ok(At {
                at: not.start..of.at.end,
                node: Typed::Not(Box::new(of)),
            })
        }
        Err(_) => compared(line),
    }
}

fn compared(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = summed(line)?;
    while let Ok(sign) = sign_among(line, &["==", "!=", "<=", ">=", "<", ">"]) {
        left = pair(sign, left, summed(line)?);
    }
    Ok(left)
}

fn summed(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = multiplied(line)?;
    while let Ok(sign) = sign_among(line, &["+", "-"]) {
        left = pair(sign, left, multiplied(line)?);
    }
    Ok(left)
}

fn multiplied(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let mut left = signed(line)?;
    while let Ok(sign) = sign_among(line, &["*", "/"]) {
        left = pair(sign, left, signed(line)?);
    }
    Ok(left)
}

fn signed(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let before = line.checkpoint();
    space(line)?;
    let from = line.current_token_start();
    let minus: ModalResult<char> = '-'.parse_next(line);
    if minus.is_err() {
        line.reset(&before);
        return said(line);
    }
    let of = signed(line)?;
    Ok(At {
        at: from..of.at.end,
        node: Typed::Minus(Box::new(of)),
    })
}

/// A value, and what it `is` where it says so.
fn said(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    let subject = value(line)?;
    let Ok(is) = keyword(line, IS) else {
        return Ok(subject);
    };
    let mut words: Vec<At<String>> = Vec::new();
    loop {
        let before = line.checkpoint();
        match name(line) {
            Ok(word) if !["and", "or"].contains(&word.node.as_str()) => words.push(word),
            _ => {
                line.reset(&before);
                break;
            }
        }
    }
    let end = words.last().map_or(is.end, |last| last.at.end);
    let said = At {
        at: words
            .first()
            .map_or(is.clone(), |first| first.at.start..end),
        node: words
            .iter()
            .map(|word| word.node.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    };
    Ok(At {
        at: subject.at.start..end,
        node: Typed::Is(Box::new(subject), said),
    })
}

fn value(line: &mut Line<'_>) -> ModalResult<At<Typed>> {
    space(line)?;
    let from = line.current_token_start();
    let digits = (
        take_while(1.., |c: char| c.is_ascii_digit()),
        opt(('.', take_while(1.., |c: char| c.is_ascii_digit()))),
    )
        .take();
    let text = delimited('"', take_while(0.., |c: char| c != '"'), '"');
    let group = delimited('(', either, (space, ')'));
    let node = alt((
        digits.try_map(|digits: &str| digits.parse::<f64>().map(Typed::Number)),
        text.map(|text: &str| Typed::Text(text.to_owned())),
        group.map(|inner| Typed::Group(Box::new(inner))),
        named,
    ))
    .parse_next(line)?;
    Ok(At {
        node,
        at: from..line.previous_token_end(),
    })
}

/// A name, with what stands in its brackets where it has them.
fn named(line: &mut Line<'_>) -> ModalResult<Typed> {
    let word = name(line)?;
    let before = line.checkpoint();
    space(line)?;
    let opens: ModalResult<char> = '('.parse_next(line);
    if opens.is_err() {
        line.reset(&before);
        return Ok(Typed::Name(word.node));
    }
    let mut args = Vec::new();
    loop {
        space(line)?;
        let closes: ModalResult<char> = ')'.parse_next(line);
        if closes.is_ok() {
            break;
        }
        if !args.is_empty() {
            let _: char = ','.parse_next(line)?;
        }
        args.push(arg(line)?);
    }
    Ok(Typed::Call(word, args))
}

/// What stands between two commas: a value, or the name it goes by and then the value.
fn arg(line: &mut Line<'_>) -> ModalResult<Arg> {
    let before = line.checkpoint();
    if let Ok(key) = name(line)
        && !["not", YES, NO].contains(&key.node.as_str())
    {
        let after = line.checkpoint();
        space(line)?;
        let begins = line.chars().next();
        let goes_on = begins.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"');
        let joins = name(line).is_ok_and(|next| [IS, "and", "or"].contains(&next.node.as_str()));
        line.reset(&after);
        if goes_on && !joins {
            let value = either(line)?;
            return Ok(Arg {
                key: Some(key),
                value,
            });
        }
    }
    line.reset(&before);
    Ok(Arg {
        key: None,
        value: either(line)?,
    })
}

struct Reading<'a> {
    names: &'a Names<'a>,
    words: &'static Words,
}

fn wrong(at: &Range<usize>, said: impl Into<String>) -> Wrong {
    Wrong {
        at: at.clone(),
        said: said.into(),
        nearest: None,
    }
}

impl Reading<'_> {
    fn value(&self, typed: &At<Typed>) -> Result<Value, Wrong> {
        match &typed.node {
            Typed::Number(number) => Ok(number_value(*number)),
            Typed::Text(text) => Ok(Value::String(text.clone())),
            Typed::Group(inner) => self.value(inner),
            Typed::Minus(of) => match self.value(of)? {
                Value::Number(number) => Ok(number_value(-number.as_f64().unwrap_or_default())),
                other => Ok(self.signed("-", number_value(0.0), other)),
            },
            Typed::Not(of) => {
                let Some(Form::Not { of: field }) = self.words.shape("not").map(|not| not.form)
                else {
                    return Err(wrong(&typed.at, "not can't be said here"));
                };
                Ok(self.word("not", [(field, self.value(of)?)]))
            }
            Typed::Pair(sign, a, b) => match self.words.shape(sign).map(|shape| shape.form) {
                Some(Form::Joined { of, .. }) => {
                    let mut joined = Vec::new();
                    self.joined(sign, typed, &mut joined)?;
                    Ok(self.word(sign, [(of, Value::Array(joined))]))
                }
                _ => Ok(self.signed(sign, self.value(a)?, self.value(b)?)),
            },
            Typed::Is(subject, said) => self.is(subject, said),
            Typed::Name(name) => self.bare(name, &typed.at),
            Typed::Call(name, args) => self.call(name, args, &typed.at, None),
        }
    }

    /// Everything one `and` or `or` joins: what is typed in a row without brackets is one list.
    fn joined(&self, sign: &str, typed: &At<Typed>, into: &mut Vec<Value>) -> Result<(), Wrong> {
        match &typed.node {
            Typed::Pair(same, a, b) if *same == sign => {
                self.joined(sign, a, into)?;
                into.push(self.value(b)?);
            }
            _ => into.push(self.value(typed)?),
        }
        Ok(())
    }

    fn word<const N: usize>(&self, word: &str, fields: [(&str, Value); N]) -> Value {
        let mut held = Map::new();
        held.insert(self.words.tag.clone(), Value::String(word.to_owned()));
        for (field, value) in fields {
            held.insert(field.to_owned(), value);
        }
        Value::Object(held)
    }

    fn signed(&self, sign: &str, a: Value, b: Value) -> Value {
        match self.words.shape(sign).map(|shape| shape.form) {
            Some(Form::Sign {
                a: first,
                b: second,
                ..
            }) => self.word(sign, [(first, a), (second, b)]),
            _ => Value::Null,
        }
    }

    fn unknown(&self, name: &str, at: &Range<usize>) -> Wrong {
        let mut known = self.words.every_typed();
        known.extend(self.names.kept.iter().flatten().cloned());
        known.extend(self.names.inputs.iter().map(|input| input.name.clone()));
        let time = nearest(name, self.names.times.iter().map(String::as_str));
        let nearest = (time.map(|time| during(&time)))
            .or_else(|| nearest(name, known.iter().map(String::as_str)));
        Wrong {
            at: at.clone(),
            said: format!("There is no word {name}"),
            nearest,
        }
    }

    fn bare(&self, name: &str, at: &Range<usize>) -> Result<Value, Wrong> {
        if name == YES || name == NO {
            return Ok(Value::Bool(name == YES));
        }
        match self.words.shape(name).map(|shape| shape.form) {
            Some(Form::Bare) => return Ok(self.word(name, [])),
            Some(Form::Call { takes, .. })
                if !asks_someone(name)
                    && !takes.iter().any(|field| self.words.needed(name, field)) =>
            {
                return Ok(self.word(name, []));
            }
            Some(Form::Call { .. }) if asks_someone(name) => {
                return Err(wrong(at, format!("Say whose: {name}(me)")));
            }
            Some(Form::Count { .. }) => {
                return Err(wrong(at, format!("Say whose: {name}(me)")));
            }
            Some(Form::Call { .. }) => {
                return Err(wrong(
                    at,
                    format!("{name} takes values in brackets: {name}(…)"),
                ));
            }
            Some(Form::Is { .. }) => {
                let said = self.said_words(name);
                return Err(wrong(
                    at,
                    format!("Say which: {name} is {}", said.join(", ")),
                ));
            }
            _ => {}
        }
        if let Some((shape, field)) = self.words.by_field(name, false) {
            return Ok(self.word(shape.word, [(field, Value::String(name.to_owned()))]));
        }
        if self.words.by_field(name, true).is_some() {
            return Err(wrong(at, format!("Say whose: {name}(me)")));
        }
        let named = |word: &str| {
            let held = self.words.named(word, name);
            held.ok_or_else(|| self.unknown(name, at))
        };
        if self.names.inputs.iter().any(|input| input.name == name) {
            return named(INPUT);
        }
        match &self.names.kept {
            Some(kept) if !kept.iter().any(|kept| kept == name) => Err(self.unknown(name, at)),
            _ => named("kept"),
        }
    }

    /// A word typed with brackets, and what it `is` where it is such a word.
    fn call(
        &self,
        name: &At<String>,
        args: &[Arg],
        at: &Range<usize>,
        is: Option<(&'static str, Value)>,
    ) -> Result<Value, Wrong> {
        let word = name.node.as_str();
        if let Some((shape, field)) = self.words.by_field(word, true) {
            let [who] = args else {
                return Err(wrong(at, format!("Say whose alone: {word}(me)")));
            };
            let asked = self.word(shape.word, [(field, Value::String(word.to_owned()))]);
            return Ok(self.about(self.value(&who.value)?, asked));
        }
        let Some(shape) = self.words.shape(word) else {
            return Err(self.unknown(word, &name.at));
        };
        let (takes, keyed): (&[&str], &[&str]) = match shape.form {
            Form::Call { takes, keyed } => (takes, keyed),
            Form::Is { .. } if is.is_none() => {
                let said = self.said_words(word).join(", ");
                return Err(wrong(at, format!("Say which: {word}(…) is {said}")));
            }
            Form::Is { takes, .. } => (takes, &[]),
            Form::Count { of, statuses } => {
                return match args {
                    [one] if one.key.is_none() => {
                        Ok(self.word(word, [(of, self.value(&one.value)?)]))
                    }
                    [who, rest @ ..] if !rest.is_empty() => {
                        let block = self.block(word, statuses, rest, at)?;
                        let asked = self.word(word, [(statuses, block)]);
                        Ok(self.about(self.value(&who.value)?, asked))
                    }
                    _ => Err(wrong(at, "count(those), or count(me, a status)")),
                };
            }
            _ => return Err(wrong(&name.at, format!("{word} takes no brackets"))),
        };
        let (who, args) = match (asks_someone(word), args) {
            (false, args) => (None, args),
            (true, [who, rest @ ..]) if who.key.is_none() => (Some(&who.value), rest),
            (true, _) => return Err(wrong(at, format!("Say whose: {word}(me)"))),
        };
        let mut held = Map::new();
        held.insert(self.words.tag.clone(), Value::String(word.to_owned()));
        if let [only] = takes
            && self.is_block(word, only)
        {
            held.insert((*only).to_owned(), self.block(word, only, args, at)?);
        } else {
            self.fill(word, (takes, keyed), args, at, &mut held)?;
        }
        if let Some((field, said)) = is {
            held.insert(field.to_owned(), said);
        }
        let asked = Value::Object(held);
        match who {
            Some(who) => Ok(self.about(self.value(who)?, asked)),
            None => Ok(asked),
        }
    }

    /// Gives the fields of `word` what stands in its brackets: by place, the ones it can do without
    /// left out first where fewer values stand there than it takes, and by name.
    fn fill(
        &self,
        word: &str,
        (takes, keyed): (&[&'static str], &[&'static str]),
        args: &[Arg],
        at: &Range<usize>,
        held: &mut Map<String, Value>,
    ) -> Result<(), Wrong> {
        let placed: Vec<&Arg> = args.iter().filter(|arg| arg.key.is_none()).collect();
        let needed = takes
            .iter()
            .filter(|field| self.words.needed(word, field))
            .count();
        if placed.len() > takes.len() || placed.len() < needed {
            let takes = takes.join(", ");
            return Err(wrong(at, format!("{word} takes {word}({takes})")));
        }
        let mut left_out = takes.len() - placed.len();
        let mut placed = placed.into_iter();
        for field in takes {
            if left_out > 0 && !self.words.needed(word, field) {
                left_out -= 1;
                continue;
            }
            if let Some(arg) = placed.next() {
                let value = self.held(self.words.field(word, field), &arg.value)?;
                held.insert((*field).to_owned(), value);
            }
        }
        for arg in args {
            let Some(key) = &arg.key else {
                continue;
            };
            let Some(field) = keyed.iter().find(|field| **field == key.node) else {
                return Err(wrong(&key.at, format!("{word} takes no {}", key.node)));
            };
            let value = self.held(self.words.field(word, field), &arg.value)?;
            held.insert((*field).to_owned(), value);
        }
        Ok(())
    }

    fn is_block(&self, word: &str, field: &str) -> bool {
        let held = schema::non_null(self.words.root, self.words.field(word, field));
        matches!(schema::kind(self.words.root, held), SchemaKind::Object)
            && !std::ptr::eq(held, self.words.whole)
    }

    /// A field that holds fields of its own: the first by place, any by name.
    fn block(
        &self,
        word: &str,
        field: &str,
        args: &[Arg],
        at: &Range<usize>,
    ) -> Result<Value, Wrong> {
        let shape = schema::non_null(self.words.root, self.words.field(word, field));
        let fields = schema::properties(shape);
        let mut held = Map::new();
        for arg in args {
            let found = match &arg.key {
                None => fields.first().filter(|_| held.is_empty()),
                Some(key) => fields.iter().find(|(name, _)| **name == key.node),
            };
            let Some((name, shape)) = found else {
                let said = arg.key.as_ref().map_or("that", |key| key.node.as_str());
                return Err(wrong(&arg.value.at, format!("{word} takes no {said}")));
            };
            let value = self.held(shape, &arg.value)?;
            let many = matches!(
                schema::kind(self.words.root, schema::non_null(self.words.root, shape)),
                SchemaKind::Array(_)
            );
            match held.get_mut(name.as_str()) {
                Some(Value::Array(list)) if many => {
                    list.extend(value.as_array().cloned().unwrap_or_default())
                }
                _ => {
                    held.insert((*name).clone(), value);
                }
            }
        }
        if held.is_empty() {
            return Err(wrong(at, format!("{word} needs to be told which")));
        }
        Ok(Value::Object(held))
    }

    /// What a field of the shape `shape` holds for what is typed.
    fn held(&self, shape: &Value, typed: &At<Typed>) -> Result<Value, Wrong> {
        let root = self.words.root;
        let shape = schema::non_null(root, shape);
        if std::ptr::eq(shape, self.words.whole) {
            return self.value(typed);
        }
        let plain = match &typed.node {
            Typed::Name(name) => Some(name.as_str()),
            Typed::Text(text) => Some(text.as_str()),
            _ => None,
        };
        if let Some(table) = schema::table_of(shape) {
            let Some(plain) = plain else {
                return Err(wrong(&typed.at, format!("Name {}", one(table))));
            };
            return self.thing(table, plain, &typed.at).map(Value::String);
        }
        match schema::kind(root, shape) {
            SchemaKind::Enum(said) => match plain {
                Some(plain) if said.iter().any(|said| said == plain) => {
                    Ok(Value::String(plain.to_owned()))
                }
                _ => Err(Wrong {
                    at: typed.at.clone(),
                    said: format!("One of {}", said.join(", ")),
                    nearest: plain
                        .and_then(|plain| nearest(plain, said.iter().map(String::as_str))),
                }),
            },
            SchemaKind::Text => plain
                .map(|plain| Value::String(plain.to_owned()))
                .ok_or_else(|| wrong(&typed.at, "A name stands here")),
            SchemaKind::Number | SchemaKind::Integer => match self.value(typed)? {
                number @ Value::Number(_) => Ok(number),
                _ => Err(wrong(&typed.at, "A number stands here")),
            },
            SchemaKind::Boolean => match plain {
                Some(YES) => Ok(Value::Bool(true)),
                Some(NO) => Ok(Value::Bool(false)),
                _ => Err(wrong(&typed.at, "yes or no")),
            },
            SchemaKind::Array(items) => Ok(Value::Array(vec![self.held(items, typed)?])),
            SchemaKind::Choice(among) => {
                let table = among.iter().find_map(|one| schema::table_of(one));
                if let (Some(table), Some(plain)) = (table, plain)
                    && let Ok(thing) = self.thing(table, plain, &typed.at)
                {
                    return Ok(Value::String(thing));
                }
                if self.words.may_be_worked_out(shape) {
                    return self.value(typed);
                }
                match (plain, table) {
                    (Some(plain), _) => Ok(Value::String(plain.to_owned())),
                    (None, Some(table)) => Err(wrong(&typed.at, format!("Name {}", one(table)))),
                    (None, None) => Err(wrong(&typed.at, "A name stands here")),
                }
            }
            _ => self.value(typed),
        }
    }

    /// What files name the thing of `table` typed as `typed` by.
    fn thing(&self, table: &str, typed: &str, at: &Range<usize>) -> Result<String, Wrong> {
        let keys = (self.names.things)(table);
        let found = keys
            .iter()
            .find(|key| key.as_str() == typed)
            .or_else(|| keys.iter().find(|key| name_of(key) == typed))
            .or_else(|| {
                keys.iter()
                    .find(|key| name_of(key).eq_ignore_ascii_case(&typed.replace(' ', "_")))
            });
        found.cloned().ok_or_else(|| Wrong {
            at: at.clone(),
            said: format!(
                "There is no {} called {typed}",
                crate::lists::one_of_kind(table)
            ),
            nearest: nearest(typed, keys.iter().map(|key| name_of(key))),
        })
    }

    fn about(&self, who: Value, asked: Value) -> Value {
        let me = self.word("me", []);
        match self.words.shape("about").map(|about| about.form) {
            Some(Form::About { who: whom, value }) if who != me => {
                self.word("about", [(whom, who), (value, asked)])
            }
            _ => asked,
        }
    }

    fn said_words(&self, word: &str) -> Vec<String> {
        let Some(Form::Is { is, .. }) = self.words.shape(word).map(|shape| shape.form) else {
            return Vec::new();
        };
        let said = self.words.said(word, is);
        said.iter().map(|held| said_as(word, held)).collect()
    }

    fn is(&self, subject: &At<Typed>, said: &At<String>) -> Result<Value, Wrong> {
        let (name, args): (&str, &[Arg]) = match &subject.node {
            Typed::Name(name) => (name.as_str(), &[]),
            Typed::Call(name, args) => (name.node.as_str(), args.as_slice()),
            _ => {
                return Err(wrong(
                    &said.at,
                    "Only a quest, a blow or why says what it is",
                ));
            }
        };
        let Some(Form::Is { is, .. }) = self.words.shape(name).map(|shape| shape.form) else {
            return Err(wrong(&said.at, format!("{name} can't say what it is")));
        };
        let held = self.words.said(name, is);
        let Some(found) = held
            .iter()
            .find(|held| said_as(name, held) == said.node || **held == said.node.replace(' ', "_"))
        else {
            let said_words = self.said_words(name);
            return Err(Wrong {
                at: said.at.clone(),
                said: format!("{name} is {}", said_words.join(", ")),
                nearest: nearest(&said.node, said_words.iter().map(String::as_str)),
            });
        };
        let is = (is, Value::String(found.clone()));
        match &subject.node {
            Typed::Call(called, _) => self.call(called, args, &subject.at, Some(is)),
            _ if asks_someone(name) => {
                Err(wrong(&subject.at, format!("Say whose: {name}(them, …)")))
            }
            _ => Ok(self.word(name, [is])),
        }
    }
}

/// How a word of an `is` is said on a line.
fn said_as(word: &str, held: &str) -> String {
    SAID_AS
        .iter()
        .find(|(of, written, _)| *of == word && *written == held)
        .map_or_else(|| held.replace('_', " "), |(_, _, said)| (*said).to_owned())
}

fn one(table: &str) -> String {
    let one = crate::lists::one_of_kind(table);
    format!("{} {one}", ui::words::article(&one))
}

pub(super) fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        Value::from(number as i64)
    } else {
        Value::from(number)
    }
}

/// The word of `known` nearest to `typed`, when one is near.
fn nearest<'a>(typed: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    let typed = typed.to_lowercase();
    known
        .map(|known| {
            (
                strsim::damerau_levenshtein(&typed, &known.to_lowercase()),
                known,
            )
        })
        .filter(|(apart, known)| *apart <= (known.len() / 2).max(1))
        .min_by_key(|(apart, _)| *apart)
        .map(|(_, known)| known.to_owned())
}

/// That it is the time of day `time`, as it is typed.
fn during(time: &str) -> String {
    format!("during({})", name_typed(time))
}

/// Whether `name` can be typed as it is: a word with no space in it.
fn is_word(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && letters.all(|c| c.is_alphanumeric() || c == '_')
        && ![YES, NO, IS, "and", "or", "not"].contains(&name)
}

fn name_typed(name: &str) -> String {
    if is_word(name) {
        name.to_owned()
    } else {
        format!("\"{name}\"")
    }
}

/// How the thing of `table` files name by `key` is typed: by its file's name where no other of
/// its kind goes by the same.
fn thing_typed(names: &Names, table: &str, key: &str) -> String {
    let short = name_of(key);
    let keys = (names.things)(table);
    let alone = keys.iter().filter(|other| name_of(other) == short).count() <= 1;
    if alone && is_word(short) {
        short.to_owned()
    } else {
        format!("\"{key}\"")
    }
}

struct Writing<'a> {
    names: &'a Names<'a>,
    words: &'static Words,
}

impl Writing<'_> {
    fn write(&self, tree: &Value, around: u8, line: &mut String) -> Option<()> {
        match tree {
            Value::Number(number) => line.push_str(&ui::words::figure(number.as_f64()?)),
            Value::Bool(held) => line.push_str(if *held { YES } else { NO }),
            Value::String(text) => line.push_str(&format!("\"{text}\"")),
            Value::Object(held) => {
                let word = held.get(&self.words.tag)?.as_str()?;
                self.write_word(word, held, None, around, line)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn write_word(
        &self,
        word: &str,
        held: &Map<String, Value>,
        who: Option<&Value>,
        around: u8,
        line: &mut String,
    ) -> Option<()> {
        let shape = self.words.shape(word)?;
        let whom = |line: &mut String| match who {
            Some(who) => self.write(who, LOOSEST, line),
            None => {
                line.push_str("me");
                Some(())
            }
        };
        match shape.form {
            Form::Bare => line.push_str(word),
            Form::Named { field } => line.push_str(held.get(field)?.as_str()?),
            Form::Own { field } => line.push_str(held.get(field)?.as_str()?),
            Form::Stat { field } => {
                line.push_str(held.get(field)?.as_str()?);
                line.push('(');
                whom(line)?;
                line.push(')');
            }
            Form::About { who, value } => {
                let asked = held.get(value)?.as_object()?;
                let of = asked.get(&self.words.tag)?.as_str()?;
                self.write_word(of, asked, Some(held.get(who)?), around, line)?;
            }
            Form::Not { of } => {
                let open = around > NOT;
                line.push_str(if open { "(not " } else { "not " });
                self.write(held.get(of)?, NOT, line)?;
                line.push_str(if open { ")" } else { "" });
            }
            Form::Joined { binds, of } => {
                let open = around > binds;
                line.push_str(if open { "(" } else { "" });
                for (place, one) in held.get(of)?.as_array()?.iter().enumerate() {
                    if place > 0 {
                        line.push_str(&format!(" {word} "));
                    }
                    self.write(one, binds + 1, line)?;
                }
                line.push_str(if open { ")" } else { "" });
            }
            Form::Sign { binds, a, b } => {
                let open = around > binds;
                line.push_str(if open { "(" } else { "" });
                self.write(held.get(a)?, binds, line)?;
                line.push_str(&format!(" {word} "));
                self.write(held.get(b)?, binds + 1, line)?;
                line.push_str(if open { ")" } else { "" });
            }
            Form::Count { of, statuses } => {
                line.push_str(word);
                line.push('(');
                match held.get(of) {
                    Some(counted) => self.write(counted, LOOSEST, line)?,
                    None => {
                        whom(line)?;
                        for said in self.block_said(word, statuses, held.get(statuses)?)? {
                            line.push_str(&format!(", {said}"));
                        }
                    }
                }
                line.push(')');
            }
            Form::Call { takes, keyed } => {
                self.write_call(word, held, (takes, keyed), who, line)?;
            }
            Form::Is { takes, is } => {
                if asks_someone(word) || !takes.is_empty() {
                    self.write_call(word, held, (takes, &[]), who, line)?;
                } else {
                    line.push_str(word);
                }
                line.push_str(&format!(" {IS} {}", said_as(word, held.get(is)?.as_str()?)));
            }
        }
        Some(())
    }

    fn write_call(
        &self,
        word: &str,
        held: &Map<String, Value>,
        (takes, keyed): (&[&str], &[&str]),
        who: Option<&Value>,
        line: &mut String,
    ) -> Option<()> {
        line.push_str(word);
        let asks = asks_someone(word);
        let mut said: Vec<String> = Vec::new();
        if asks {
            let mut whom = String::new();
            match who {
                Some(who) => self.write(who, LOOSEST, &mut whom)?,
                None => whom.push_str("me"),
            }
            said.push(whom);
        }
        if let [only] = takes
            && let Some(block @ Value::Object(_)) = held.get(*only)
            && schema::table_of(self.words.field(word, only)).is_none()
            && block.get(&self.words.tag).is_none()
        {
            said.extend(self.block_said(word, only, block)?);
        } else {
            for field in takes {
                if let Some(value) = held.get(*field) {
                    said.push(self.held(self.words.field(word, field), value)?);
                }
            }
            for field in keyed {
                if let Some(value) = held.get(*field) {
                    let value = self.held(self.words.field(word, field), value)?;
                    said.push(format!("{field} {value}"));
                }
            }
        }
        if asks || !said.is_empty() {
            line.push_str(&format!("({})", said.join(", ")));
        }
        Some(())
    }

    /// The fields of a block as they stand in brackets: the first by place, the others by name.
    fn block_said(&self, word: &str, field: &str, block: &Value) -> Option<Vec<String>> {
        let shape = schema::non_null(self.words.root, self.words.field(word, field));
        let fields = schema::properties(shape);
        let mut all = Vec::new();
        for (place, (name, shape)) in fields.iter().enumerate() {
            let Some(value) = block.get(name.as_str()) else {
                continue;
            };
            let each: Vec<&Value> = match value {
                Value::Array(list) => list.iter().collect(),
                one => vec![one],
            };
            for one in each {
                let said = self.held(shape, one)?;
                all.push(if place == 0 {
                    said
                } else {
                    format!("{name} {said}")
                });
            }
        }
        Some(all)
    }

    /// How what a field of the shape `shape` holds is typed.
    fn held(&self, shape: &Value, value: &Value) -> Option<String> {
        let root = self.words.root;
        let shape = schema::non_null(root, shape);
        if std::ptr::eq(shape, self.words.whole) {
            let mut line = String::new();
            self.write(value, LOOSEST, &mut line)?;
            return Some(line);
        }
        if let (Some(table), Some(key)) = (schema::table_of(shape), value.as_str()) {
            return Some(thing_typed(self.names, table, key));
        }
        match (schema::kind(root, shape), value) {
            (SchemaKind::Array(items), Value::Array(list)) => {
                let said: Option<Vec<String>> =
                    list.iter().map(|one| self.held(items, one)).collect();
                Some(said?.join(" "))
            }
            (SchemaKind::Choice(among), Value::String(text)) => {
                let table = among
                    .iter()
                    .find_map(|one| schema::table_of(one))
                    .filter(|table| engine::core::content::table_of(text) == Some(*table));
                Some(match table {
                    Some(table) => thing_typed(self.names, table, text),
                    None => name_typed(text),
                })
            }
            (SchemaKind::Enum(_) | SchemaKind::Text, Value::String(text)) => Some(name_typed(text)),
            (_, Value::Bool(held)) => Some(if *held { YES } else { NO }.to_owned()),
            (_, Value::Number(number)) => Some(ui::words::figure(number.as_f64()?)),
            _ => {
                let mut line = String::new();
                self.write(value, LOOSEST, &mut line)?;
                Some(line)
            }
        }
    }
}

/// A result as a line shows it, to three decimals: it is worked out, no number of a file, and the
/// game counts in shorter numbers than the editor reads them as.
pub(crate) fn result_typed(number: f64) -> String {
    ui::words::figure((number * 1000.0).round() / 1000.0)
}

fn asks_someone(word: &str) -> bool {
    Vocabulary::get().asks_someone(word)
}

/// What can stand where a line is being typed.
enum Asked {
    Anything,
    /// Whom a word asks of.
    Someone,
    /// One of the things of a kind, or where it says so an input that names one.
    Thing {
        table: String,
        or_input: bool,
    },
    /// One of these words.
    Said(Vec<String>),
    /// One of the game's times of day.
    Time,
    /// Around whom or where it looks, where nobody is known for it to look around.
    Around,
}

/// What the place right after `before` asks for: the words of an `is`, or what the value of a
/// call at that place is.
fn asked_at(before: &str, words: &Words, known: Known) -> Asked {
    let trimmed = before.trim_end();
    if let Some(subject) = trimmed.strip_suffix(IS)
        && subject.ends_with(char::is_whitespace)
    {
        let subject = subject.trim_end();
        let named = match subject.strip_suffix(')') {
            Some(_) => opening(subject, subject.len() - 1).map(|opens| &subject[..opens]),
            None => Some(subject),
        };
        let word = named.map(last_word).unwrap_or_default();
        if let Some(Form::Is { is, .. }) = words.shape(word).map(|shape| shape.form) {
            let said = words.said(word, is);
            return Asked::Said(said.iter().map(|held| said_as(word, held)).collect());
        }
        return Asked::Anything;
    }
    let mut depth = 0;
    let mut place = 0;
    for (at, c) in before.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth > 0 => depth -= 1,
            ',' if depth == 0 => place += 1,
            '(' => {
                let word = last_word(&before[..at]);
                return asked_in(word, place, words, known);
            }
            _ => {}
        }
    }
    Asked::Anything
}

/// Where the bracket that closes at `closes` opens.
fn opening(line: &str, closes: usize) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in line[..=closes].char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

fn last_word(line: &str) -> &str {
    let line = line.trim_end();
    let begins = line
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(line.len(), |(at, _)| at);
    &line[begins..]
}

fn asked_in(word: &str, place: usize, words: &Words, known: Known) -> Asked {
    let of_stat = |shape: &Shape| match shape.form {
        Form::Stat { field } => words
            .said(shape.word, field)
            .iter()
            .any(|stat| stat == word),
        _ => false,
    };
    if SHAPES.iter().any(of_stat) {
        return Asked::Someone;
    }
    let looks_around = |shape: &Shape| match shape.form {
        Form::Call { takes, keyed } => place >= takes.len() && keyed.contains(&"from"),
        _ => false,
    };
    if !known.me && words.shape(word).is_some_and(looks_around) {
        return Asked::Around;
    }
    let takes: &[&str] = match words.shape(word).map(|shape| shape.form) {
        Some(Form::Call { takes, .. } | Form::Is { takes, .. }) => takes,
        _ => return Asked::Anything,
    };
    let asks = asks_someone(word);
    if asks && place == 0 {
        return Asked::Someone;
    }
    let Some(field) = place
        .checked_sub(usize::from(asks))
        .and_then(|place| takes.get(place))
    else {
        return Asked::Anything;
    };
    let root = words.root;
    let mut shape = schema::non_null(root, words.field(word, field));
    if matches!(schema::kind(root, shape), SchemaKind::Object)
        && !std::ptr::eq(shape, words.whole)
        && let Some((_, first)) = schema::properties(shape).first()
    {
        shape = schema::non_null(root, first);
    }
    if let Some(table) = schema::table_of(shape) {
        return Asked::Thing {
            table: table.to_owned(),
            or_input: false,
        };
    }
    if SchemaMark::TimeOfDay.is_on(shape) {
        return Asked::Time;
    }
    match schema::kind(root, shape) {
        SchemaKind::Enum(said) => Asked::Said(said),
        SchemaKind::Choice(among) => {
            among
                .iter()
                .find_map(|one| schema::table_of(one))
                .map_or(Asked::Anything, |table| Asked::Thing {
                    table: table.to_owned(),
                    or_input: words.may_be_worked_out(shape),
                })
        }
        _ => Asked::Anything,
    }
}

const THERE: &str = "there";
const EVERYONE: &str = "everyone";
const ME: (&str, &str) = ("me", "Whoever does it");
const THEM: (&str, &str) = ("them", "Whoever it is about");

impl Known {
    /// Those known, by the word each is typed as, with what it means.
    fn offered(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let known = [(self.me, ME), (self.them, THEM)];
        known.into_iter().filter(|(is, _)| *is).map(|(_, who)| who)
    }
}

/// Whom a word can ask of by a name alone.
fn people(names: &Names) -> Vec<Offer> {
    let known = names
        .known
        .offered()
        .map(|(who, means)| (who.to_owned(), means));
    let kept = names.kept.iter().flatten();
    let kept = kept.map(|name| (name.clone(), "Kept above"));
    let offered = known.chain(kept).map(|(text, means)| Offer {
        text,
        means: means.to_owned(),
    });
    let inputs = names.inputs.iter().filter(|input| input.names_someone());
    offered.chain(inputs.map(InputName::offer)).collect()
}

/// Every word that can begin a value, as it is typed, and the names known here.
fn anything(words: &Words, names: &Names) -> Vec<Offer> {
    let mut offered: Vec<Offer> = names.inputs.iter().map(InputName::offer).collect();
    let mut offer = |text: String, means: &str| {
        offered.push(Offer {
            text,
            means: means.to_owned(),
        });
    };
    for name in names.kept.iter().flatten() {
        offer(name.clone(), "Kept above");
    }
    for shape in SHAPES {
        let word = shape.word;
        match shape.form {
            Form::Bare
                if [ME.0, THEM.0].contains(&word)
                    && !names.known.offered().any(|(who, _)| who == word) => {}
            Form::Bare | Form::Not { .. } => offer(word.to_owned(), shape.means),
            Form::Own { field } => {
                for said in words.said(word, field) {
                    offer(said.clone(), &format!("Its own {}", said.replace('_', " ")));
                }
            }
            Form::Stat { field } => {
                for said in words.said(word, field) {
                    let stat = said.replace('_', " ");
                    if names.known.nobody() {
                        offer(format!("{said}("), &format!("Someone's {stat}"));
                    }
                    for (who, _) in names.known.offered() {
                        let whose = if who == ME.0 { "My" } else { "Their" };
                        offer(format!("{said}({who})"), &format!("{whose} {stat}"));
                    }
                }
            }
            Form::Call { takes: [], .. } if asks_someone(word) => {
                if names.known.nobody() {
                    offer(format!("{word}("), shape.means);
                }
                for (who, _) in names.known.offered() {
                    offer(format!("{word}({who})"), shape.means);
                }
            }
            Form::Call { .. } | Form::Is { .. } if asks_someone(word) => {
                if names.known.nobody() {
                    offer(format!("{word}("), shape.means);
                }
                for (who, _) in names.known.offered() {
                    offer(format!("{word}({who}, "), shape.means);
                }
            }
            Form::Call { takes, .. } if !takes.iter().any(|field| words.needed(word, field)) => {
                offer(word.to_owned(), shape.means);
            }
            Form::Call { .. } | Form::Count { .. } => offer(format!("{word}("), shape.means),
            Form::Is { .. } => offer(format!("{word} {IS} "), shape.means),
            Form::Joined { .. } | Form::Sign { .. } | Form::Named { .. } | Form::About { .. } => {}
        }
    }
    offered
}

/// The words a line knows how to type, by the name files hold each under.
pub fn words_typed() -> impl Iterator<Item = &'static str> {
    SHAPES.iter().map(|shape| shape.word)
}

/// The number `tree` comes to where every word of it is a number `known` knows or a sum of
/// such: none where it asks what only the running game can answer.
pub fn worked_out(tree: &Value, known: &dyn Fn(&Value) -> Option<f64>) -> Option<f64> {
    let words = Words::get();
    let held = match tree {
        Value::Number(number) => return number.as_f64(),
        Value::Object(held) => held,
        _ => return None,
    };
    let word = held.get(&words.tag)?.as_str()?;
    let of = |field: &str| worked_out(held.get(field)?, known);
    match words.shape(word)?.form {
        Form::Sign { a, b, .. } => {
            let (a, b) = (of(a)?, of(b)?);
            match word {
                "+" => Some(a + b),
                "-" => Some(a - b),
                "*" => Some(a * b),
                "/" if b != 0.0 => Some(a / b),
                _ => None,
            }
        }
        Form::Call { takes: [a, b], .. } if word == "min" => Some(of(a)?.min(of(b)?)),
        Form::Call { takes: [a, b], .. } if word == "max" => Some(of(a)?.max(of(b)?)),
        Form::Call {
            takes: [of_field], ..
        } if word == "round" => Some(of(of_field)?.round()),
        _ => known(tree),
    }
}

/// `share`, a number or a formula of a share, as one of per cents.
pub(super) fn in_per_cent(share: &Value) -> Value {
    match share.as_f64() {
        // What a number loses to being counted in halves shows in no place a file has.
        Some(share) => number_value((share * HUNDRED * 1e9).round() / 1e9),
        None => by_hundred(share, "*", "/"),
    }
}

/// `per_cent`, a number or a formula of per cents, as one of a share.
pub(super) fn as_share(per_cent: &Value) -> Value {
    match per_cent.as_f64() {
        Some(per_cent) => number_value(per_cent / HUNDRED),
        None => by_hundred(per_cent, "/", "*"),
    }
}

const HUNDRED: f64 = 100.0;

/// The formula `tree` with `sign` and a hundred after it, or without the hundred `undone` puts
/// there, so that one way after the other changes nothing.
fn by_hundred(tree: &Value, sign: &str, undone: &str) -> Value {
    let words = Words::get();
    let between = |sign: &str| match words.shape(sign)?.form {
        Form::Sign { a, b, .. } => Some((a, b)),
        _ => None,
    };
    let Value::Object(held) = tree else {
        return tree.clone();
    };
    if held.get(&words.tag).and_then(Value::as_str) == Some(undone)
        && let Some((first, second)) = between(undone)
        && held.get(second).and_then(Value::as_f64) == Some(HUNDRED)
        && let Some(within) = held.get(first)
    {
        return within.clone();
    }
    let Some((first, second)) = between(sign) else {
        return tree.clone();
    };
    let mut whole = Map::new();
    whole.insert(words.tag.clone(), Value::String(sign.to_owned()));
    whole.insert(first.to_owned(), tree.clone());
    whole.insert(second.to_owned(), number_value(HUNDRED));
    Value::Object(whole)
}

/// The word a formula's tree says its name in, and that name: `own` and which of its numbers.
pub fn word_of(tree: &Value) -> Option<(&str, Option<&str>)> {
    let words = Words::get();
    let held = tree.as_object()?;
    let word = held.get(&words.tag)?.as_str()?;
    let said = match words.shape(word)?.form {
        Form::Own { field } | Form::Stat { field } => held.get(field)?.as_str(),
        _ => None,
    };
    Some((word, said))
}

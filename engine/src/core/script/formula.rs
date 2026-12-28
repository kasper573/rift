//! What a file works out: a number, a text, or a word that asks the game something.

use std::any::Any;
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use super::comes_to::{Gives, NumberFormula, ThingInput, Who, WholeFormula, YesNoFormula};
use super::kinds::{Opened, SaysAlike, defined_once};
use super::lower::Lowering;
use super::says::{WordForm, WordSays, binds};
use super::vocabulary::Vocabulary;
use super::{Expr, Fill, RunnerKind, ValueType};
use crate::core::content::{ContentFile, ContentId};

/// The field a word is named in.
const TYPE: &str = "type";

/// A word of formulas, as the mechanic it asks about declares it.
pub trait WordDef: dyn_clone::DynClone + SaysAlike + Any + Send + Sync {
    fn lower(&self, cx: &mut Lowering) -> Expr;

    fn gives() -> Gives
    where
        Self: Sized;

    /// The kinds of owner whose steps may read it; every kind when it names none.
    fn owners() -> &'static [RunnerKind]
    where
        Self: Sized,
    {
        &[]
    }

    /// Whether every world of the game answers it alike, as a condition of the sky must be: asked
    /// of its owner where it asks something of someone.
    fn is_shared() -> bool
    where
        Self: Sized,
    {
        false
    }

    /// Whether it names the owner of the script itself.
    fn names_owner() -> bool
    where
        Self: Sized,
    {
        false
    }

    /// Whether it asks something of someone, whom `about` may name: so of a word only some forms
    /// of which do, which refuses the others in an `about` itself.
    fn asks_someone() -> bool
    where
        Self: Sized,
    {
        false
    }
}

dyn_clone::clone_trait_object!(WordDef);

#[derive(Clone, PartialEq)]
pub enum Formula {
    Whole(i64),
    Number(f64),
    YesNo(bool),
    Text(String),
    Word(Word),
}

/// A word of any registered kind.
#[derive(Clone)]
pub struct Word(Box<dyn WordDef>);

impl PartialEq for Word {
    fn eq(&self, other: &Word) -> bool {
        (*self.0).says_as(&*other.0)
    }
}

impl Word {
    pub fn new<C: WordDef>(word: C) -> Word {
        Word(Box::new(word))
    }

    /// What the word is, when it is a `C`.
    pub fn downcast_ref<C: WordDef>(&self) -> Option<&C> {
        let held: &dyn Any = &*self.0;
        held.downcast_ref()
    }

    pub fn name(&self) -> &'static str {
        let held: &dyn Any = &*self.0;
        Vocabulary::get()
            .words
            .name_of(held.type_id())
            .expect("a word is of a registered kind")
    }

    pub(super) fn def(&self) -> &dyn WordDef {
        &*self.0
    }
}

impl Formula {
    pub fn word<C: WordDef>(word: C) -> Formula {
        Formula::Word(Word::new(word))
    }

    /// What a node before the one that says it hands on, by the name that one reads it by.
    pub fn value(name: &str) -> Formula {
        Formula::word(ValueWord {
            value: name.to_owned(),
        })
    }

    /// The name the formula reads a value by, when it is nothing else.
    pub fn as_value(&self) -> Option<&str> {
        match self {
            Formula::Word(word) => word
                .downcast_ref::<ValueWord>()
                .map(|word| word.value.as_str()),
            _ => None,
        }
    }

    /// The number the formula is, when it is one as it stands.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Formula::Whole(number) => Some(*number as f64),
            Formula::Number(number) => Some(*number),
            _ => None,
        }
    }
}

impl fmt::Debug for Formula {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Formula::Whole(number) => number.fmt(f),
            Formula::Number(number) => number.fmt(f),
            Formula::YesNo(yes) => yes.fmt(f),
            Formula::Text(text) => text.fmt(f),
            Formula::Word(word) => f.write_str(word.name()),
        }
    }
}

impl Serialize for Formula {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Formula::Whole(number) => serializer.serialize_i64(*number),
            Formula::Number(number) => serializer.serialize_f64(*number),
            Formula::YesNo(yes) => serializer.serialize_bool(*yes),
            Formula::Text(text) => serializer.serialize_str(text),
            Formula::Word(word) => {
                let (name, body) = Vocabulary::get().words.write(word.def())?;
                let mut map = serializer.serialize_map(Some(body.len() + 1))?;
                map.serialize_entry(TYPE, name)?;
                for (field, value) in &body {
                    map.serialize_entry(field, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Formula {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Formula, D::Error> {
        deserializer.deserialize_any(FormulaVisitor)
    }
}

impl JsonSchema for Formula {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Formula")
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        defined_once(generator, "Formula", |generator| {
            let words = Vocabulary::get().words.schema(generator, TYPE);
            json_schema!({
                "anyOf": [{ "type": "number" }, { "type": "boolean" }, { "type": "string" }, words],
            })
        })
    }
}

struct FormulaVisitor;

impl<'de> Visitor<'de> for FormulaVisitor {
    type Value = Formula;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a formula: a number, a text, or a word named by its `type`")
    }

    fn visit_bool<E: de::Error>(self, yes: bool) -> Result<Formula, E> {
        Ok(Formula::YesNo(yes))
    }

    fn visit_i64<E: de::Error>(self, number: i64) -> Result<Formula, E> {
        Ok(Formula::Whole(number))
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<Formula, E> {
        i64::try_from(number)
            .map(Formula::Whole)
            .map_err(|_| E::custom(format!("{number} is more than a formula counts to")))
    }

    fn visit_f64<E: de::Error>(self, number: f64) -> Result<Formula, E> {
        Ok(Formula::Number(number))
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Formula, E> {
        Ok(Formula::Text(text.to_owned()))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Formula, A::Error> {
        Vocabulary::get()
            .words
            .read_tagged(TYPE, map)
            .map(|word| Formula::Word(Word(word)))
    }
}

/// What is written as a formula or as something else a field also takes: words of its own, or an
/// object that is no formula.
pub trait Mixed<'de>: From<Formula> {
    const EXPECTING: &'static str;
    /// The fields of the object that is no formula.
    const FIELDS: &'static [&'static str] = &[];

    /// What `text` is, where it is more than a text.
    fn from_text<E: de::Error>(text: &str) -> Result<Self, E> {
        Ok(Self::from(Formula::Text(text.to_owned())))
    }

    /// What an object that starts with one of `FIELDS` is.
    fn from_object<A: MapAccess<'de>>(_map: Opened<A>) -> Result<Self, A::Error> {
        Err(de::Error::custom(format!("expected {}", Self::EXPECTING)))
    }
}

pub fn read_mixed<'de, T: Mixed<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    deserializer.deserialize_any(MixedVisitor(PhantomData))
}

struct MixedVisitor<T>(PhantomData<fn() -> T>);

impl<'de, T: Mixed<'de>> Visitor<'de> for MixedVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(T::EXPECTING)
    }

    fn visit_bool<E: de::Error>(self, yes: bool) -> Result<T, E> {
        FormulaVisitor.visit_bool(yes).map(T::from)
    }

    fn visit_i64<E: de::Error>(self, number: i64) -> Result<T, E> {
        FormulaVisitor.visit_i64(number).map(T::from)
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<T, E> {
        FormulaVisitor.visit_u64(number).map(T::from)
    }

    fn visit_f64<E: de::Error>(self, number: f64) -> Result<T, E> {
        FormulaVisitor.visit_f64(number).map(T::from)
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<T, E> {
        T::from_text(text)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        let map = Opened::read(map)?;
        if map.first().is_some_and(|first| T::FIELDS.contains(&first)) {
            T::from_object(map)
        } else {
            FormulaVisitor.visit_map(map).map(T::from)
        }
    }
}

/// A thing named by its path, or the input that names it.
#[derive(Clone)]
pub enum Named<Row> {
    Thing(ContentId<Row>),
    Formula(Formula),
}

impl<Row> PartialEq for Named<Row> {
    fn eq(&self, other: &Named<Row>) -> bool {
        match (self, other) {
            (Named::Thing(one), Named::Thing(other)) => one == other,
            (Named::Formula(one), Named::Formula(other)) => one == other,
            _ => false,
        }
    }
}

impl<Row> From<Formula> for Named<Row> {
    fn from(formula: Formula) -> Named<Row> {
        Named::Formula(formula)
    }
}

impl<Row: ContentFile> Named<Row> {
    pub fn lower(&self, cx: &mut Lowering) -> Fill<ContentId<Row>> {
        match self {
            Named::Thing(id) => Fill::Const(*id),
            Named::Formula(formula) => Fill::Var {
                var: cx.input_named_by(formula, "the path of a thing, or an input that takes one"),
            },
        }
    }
}

impl<'de, Row: ContentFile> Mixed<'de> for Named<Row> {
    const EXPECTING: &'static str = "the path of a thing, or an input";

    fn from_text<E: de::Error>(text: &str) -> Result<Named<Row>, E> {
        ContentId::deserialize(de::value::StrDeserializer::new(text)).map(Named::Thing)
    }
}

impl<'de, Row: ContentFile> Deserialize<'de> for Named<Row> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Named<Row>, D::Error> {
        read_mixed(deserializer)
    }
}

impl<Row: ContentFile> Serialize for Named<Row> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Named::Thing(id) => id.serialize(serializer),
            Named::Formula(formula) => formula.serialize(serializer),
        }
    }
}

impl<Row: ContentFile> JsonSchema for Named<Row> {
    fn schema_name() -> Cow<'static, str> {
        Cow::Owned(format!("Named_{}", Row::TABLE))
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let thing = generator.subschema_for::<ContentId<Row>>();
        let input = generator.subschema_for::<ThingInput>();
        json_schema!({ "anyOf": [thing, input] })
    }
}

/// Registers the words that ask nothing of the game.
pub(super) fn words(vocabulary: &mut Vocabulary) {
    const OF: &str = "of";
    let pair = |binds, means| WordSays::new(WordForm::sign(binds), means);
    let of_two = |means| WordSays::new(WordForm::call(&["a", "b"]), means);
    vocabulary
        .word::<Each>("each", WordSays::new(WordForm::Bare, "The one being moved"))
        .word::<About>(
            "about",
            WordSays::new(
                WordForm::About {
                    who: "who",
                    value: "value",
                },
                "What a word gives, asked of someone",
            ),
        )
        .word::<ValueWord>(
            "value",
            WordSays::new(
                WordForm::ValueName { value: "value" },
                "What a node before this one hands on",
            ),
        )
        .word::<IsWord>(
            "is",
            WordSays::new(
                WordForm::ValueIs {
                    value: "value",
                    is: "is",
                },
                "Whether what a node before this one hands on is that",
            ),
        )
        .word::<RandomWord>(
            "random",
            of_two("A whole number from one to the other, by chance"),
        )
        .word::<Round>(
            "round",
            WordSays::new(WordForm::call(&[OF]), "The nearest whole number"),
        )
        .word::<Not>(
            "not",
            WordSays::new(
                WordForm::Before {
                    binds: binds::NOT,
                    of: OF,
                },
                "Holds when what follows doesn't",
            ),
        )
        .word::<And>(
            "and",
            WordSays::new(
                WordForm::Joined {
                    binds: binds::AND,
                    of: OF,
                },
                "Both hold",
            ),
        )
        .word::<Or>(
            "or",
            WordSays::new(
                WordForm::Joined {
                    binds: binds::OR,
                    of: OF,
                },
                "Either holds",
            ),
        )
        .word::<Smaller>("min", of_two("The smaller of two"))
        .word::<Larger>("max", of_two("The larger of two"))
        .word::<Equal>("==", pair(binds::COMPARED, "Equal"))
        .word::<NotEqual>("!=", pair(binds::COMPARED, "Not equal"))
        .word::<Less>("<", pair(binds::COMPARED, "Less than"))
        .word::<AtMost>("<=", pair(binds::COMPARED, "At most"))
        .word::<More>(">", pair(binds::COMPARED, "More than"))
        .word::<AtLeast>(">=", pair(binds::COMPARED, "At least"))
        .word::<Add>("+", pair(binds::SUMMED, "Added"))
        .word::<Subtract>("-", pair(binds::SUMMED, "Taken off"))
        .word::<Multiply>("*", pair(binds::MULTIPLIED, "Times"))
        .word::<Divide>("/", pair(binds::MULTIPLIED, "Divided by"));
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Each {}

impl WordDef for Each {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.each()
    }

    fn gives() -> Gives {
        Gives::Always(ValueType::Actor)
    }
}

/// Asks `value` of someone else than the owner of the script.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct About {
    who: Who,
    value: Box<Formula>,
}

impl WordDef for About {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        let Formula::Word(value) = &*self.value else {
            return cx.wrong("asks of nobody", "a word that asks something of someone");
        };
        if !Vocabulary::get().asks_someone(value.name()) {
            return cx.wrong(
                "asks of nobody",
                format!("`{}` asks of nobody", value.name()),
            );
        }
        cx.about(&self.who, value.def())
    }

    fn gives() -> Gives {
        Gives::Asked
    }
}

/// What a node before the one it stands in hands on, by the name the node reads it by.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ValueWord {
    value: String,
}

impl WordDef for ValueWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.value(&self.value)
    }

    fn gives() -> Gives {
        Gives::Wired
    }
}

/// Whether what a node before the one it stands in hands on can be said to be `is`.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IsWord {
    value: String,
    is: String,
}

impl WordDef for IsWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.value_is(&self.value, &self.is)
    }

    fn gives() -> Gives {
        HOLDS
    }
}

/// Why a step was unable to do what it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum UnableReason {
    BarredMount,
    BlockedWay,
    Interruption,
    LostTarget,
    MissingItems,
    NoEntry,
    NoGround,
    NoRoom,
    NobodyThere,
    NothingSpawned,
    UnavailableQuest,
    UnfinishedQuest,
    UnusableSkill,
    UnwearableItem,
    UnwornItem,
    Ward,
}

/// A whole number from `a` to `b`, each as likely.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RandomWord {
    a: Box<WholeFormula>,
    b: Box<WholeFormula>,
}

impl WordDef for RandomWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        if !cx.is_asked_once() {
            return cx.wrong(
                "drawn anew each time",
                "a number by chance is drawn as a step is done: this is asked again and again",
            );
        }
        Expr::Random {
            a: Box::new(cx.formula(&self.a)),
            b: Box::new(cx.formula(&self.b)),
        }
    }

    fn gives() -> Gives {
        Gives::Always(ValueType::Integer)
    }
}

/// Words that work one thing out of `of`.
macro_rules! of_words {
    ($($word:ident of $of:ty, gives $gives:ident: |$cx:ident, $held:ident| $lowered:expr;)*) => {$(
        #[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $word {
            of: $of,
        }

        impl WordDef for $word {
            fn lower(&self, $cx: &mut Lowering) -> Expr {
                let $held = &self.of;
                $lowered
            }

            fn gives() -> Gives {
                Gives::Always(ValueType::$gives)
            }

            fn is_shared() -> bool {
                true
            }
        }
    )*};
}

of_words! {
    Round of Box<NumberFormula>, gives Integer: |cx, of| Expr::Round { of: Box::new(cx.formula(of)) };
    Not of Box<YesNoFormula>, gives Boolean: |cx, of| Expr::Not { of: Box::new(cx.formula(of)) };
    And of Vec<YesNoFormula>, gives Boolean: |cx, of| Expr::All { of: of.iter().map(|part| cx.formula(part)).collect() };
    Or of Vec<YesNoFormula>, gives Boolean: |cx, of| Expr::Any { of: of.iter().map(|part| cx.formula(part)).collect() };
}

const HOLDS: Gives = Gives::Always(ValueType::Boolean);

/// Words that compare `a` and `b`, or work a number out of them.
macro_rules! pair_words {
    ($($word:ident of $of:ty, as $expr:ident, gives $gives:expr;)*) => {$(
        #[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $word {
            a: Box<$of>,
            b: Box<$of>,
        }

        impl WordDef for $word {
            fn lower(&self, cx: &mut Lowering) -> Expr {
                Expr::$expr {
                    a: Box::new(cx.formula(&self.a)),
                    b: Box::new(cx.formula(&self.b)),
                }
            }

            fn gives() -> Gives {
                $gives
            }

            fn is_shared() -> bool {
                true
            }
        }
    )*};
}

pair_words! {
    Smaller of NumberFormula, as Min, gives Gives::Worked;
    Larger of NumberFormula, as Max, gives Gives::Worked;
    Equal of Formula, as Equal, gives HOLDS;
    NotEqual of Formula, as NotEqual, gives HOLDS;
    Less of NumberFormula, as Less, gives HOLDS;
    AtMost of NumberFormula, as AtMost, gives HOLDS;
    More of NumberFormula, as More, gives HOLDS;
    AtLeast of NumberFormula, as AtLeast, gives HOLDS;
    Add of NumberFormula, as Add, gives Gives::Worked;
    Subtract of NumberFormula, as Subtract, gives Gives::Worked;
    Multiply of NumberFormula, as Multiply, gives Gives::Worked;
    Divide of NumberFormula, as Divide, gives Gives::Always(ValueType::Number);
}

/// What a word declared by [`asking_words`] or [`plain_words`] gives: always a value of one type, or
/// what an expression in brackets says.
macro_rules! gives {
    (($gives:expr)) => {
        $gives
    };
    ($ty:ident) => {
        crate::core::script::Gives::Always(crate::core::script::ValueType::$ty)
    };
}

/// Declares words that ask something of someone, whom `about` may name: what each holds, what it
/// gives, whether every world answers it alike, and what it asks of `of`, which is nothing where
/// that is whoever the flow is about.
macro_rules! asking_words {
    ($($word:ident { $($field:ident: $ty:ty),* $(,)? }
        gives $gives:tt
        $(shared $shared:literal)?
        => |$held:ident, $cx:ident, $of:ident| $asks:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $word {
            $(pub $field: $ty,)*
        }

        impl crate::core::script::WordDef for $word {
            fn lower(&self, $cx: &mut crate::core::script::Lowering) -> crate::core::script::Expr {
                let $held = self;
                let $of = $cx.asked_of();
                $asks
            }

            fn gives() -> crate::core::script::Gives {
                crate::core::script::formula::gives!($gives)
            }

            $(fn is_shared() -> bool {
                $shared
            })?

            fn asks_someone() -> bool {
                true
            }
        }
    )*};
}

/// Declares words that ask of nobody: what each holds, what it gives, the owners it is for, whether
/// every world answers it alike, and what it comes to.
macro_rules! plain_words {
    ($($word:ident { $($field:ident: $ty:ty),* $(,)? }
        gives $gives:tt
        $(only for [$($owner:path),+])?
        $(shared $shared:literal)?
        => |$held:ident, $cx:ident| $asks:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $word {
            $(pub $field: $ty,)*
        }

        impl crate::core::script::WordDef for $word {
            fn lower(&self, $cx: &mut crate::core::script::Lowering) -> crate::core::script::Expr {
                let $held = self;
                $asks
            }

            fn gives() -> crate::core::script::Gives {
                crate::core::script::formula::gives!($gives)
            }

            $(fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            })?

            $(fn is_shared() -> bool {
                $shared
            })?
        }
    )*};
}

/// Declares the words that name the one a script belongs to, each for its kinds of owner.
macro_rules! owner_words {
    ($($word:ident for [$($owner:path),+];)*) => {$(
        #[derive(schemars::JsonSchema, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $word {}

        impl crate::core::script::WordDef for $word {
            fn lower(&self, cx: &mut crate::core::script::Lowering) -> crate::core::script::Expr {
                cx.itself()
            }

            fn gives() -> crate::core::script::Gives {
                crate::core::script::Gives::Always(crate::core::script::ValueType::Actor)
            }

            fn owners() -> &'static [crate::core::script::RunnerKind] {
                &[$($owner),+]
            }

            fn names_owner() -> bool {
                true
            }
        }
    )*};
}

pub(crate) use {asking_words, gives, owner_words, plain_words};

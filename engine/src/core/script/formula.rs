//! What a file works out: a number, a text, or a word that asks the game something.

use std::any::Any;
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use super::kinds::{Opened, defined_once};
use super::lower::Lowering;
use super::vocabulary::Vocabulary;
use super::{Expr, Fill};
use crate::core::content::{ContentFile, ContentId};

/// The field a word is named in.
const TYPE: &str = "type";

/// A word of formulas, as the mechanic it asks about declares it.
pub trait WordDef: dyn_clone::DynClone + Any + Send + Sync {
    fn lower(&self, cx: &mut Lowering) -> Expr;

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

#[derive(Clone)]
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

/// A formula that names someone, or several.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Who(pub Formula);

impl Formula {
    pub fn word<C: WordDef>(word: C) -> Formula {
        Formula::Word(Word::new(word))
    }

    /// The input the formula reads, when it is nothing else.
    pub fn as_input(&self) -> Option<&str> {
        match self {
            Formula::Word(word) => word
                .downcast_ref::<InputWord>()
                .map(|word| word.input.as_str()),
            _ => None,
        }
    }

    /// Whether it is *me* and nothing else.
    pub fn is_me(&self) -> bool {
        matches!(self, Formula::Word(word) if word.downcast_ref::<Me>().is_some())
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
        let formula = generator.subschema_for::<Formula>();
        json_schema!({ "anyOf": [thing, formula] })
    }
}

/// Registers the words that ask nothing of the game.
pub(super) fn words(vocabulary: &mut Vocabulary) {
    vocabulary
        .word::<Me>("me")
        .word::<Them>("them")
        .word::<Each>("each")
        .word::<About>("about")
        .word::<KeptWord>("kept")
        .word::<InputWord>("input")
        .word::<WhyWord>("why")
        .word::<Round>("round")
        .word::<Not>("not")
        .word::<And>("and")
        .word::<Or>("or")
        .word::<Smaller>("min")
        .word::<Larger>("max")
        .word::<Equal>("==")
        .word::<NotEqual>("!=")
        .word::<Less>("<")
        .word::<AtMost>("<=")
        .word::<More>(">")
        .word::<AtLeast>(">=")
        .word::<Add>("+")
        .word::<Subtract>("-")
        .word::<Multiply>("*")
        .word::<Divide>("/");
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Me {}

impl WordDef for Me {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.me()
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Them {}

impl WordDef for Them {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.them()
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Each {}

impl WordDef for Each {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.each()
    }
}

/// Asks `value` of someone else than *me*.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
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
        if matches!(&self.who.0, Formula::Word(who) if who.downcast_ref::<Me>().is_some()) {
            return cx.wrong(
                "asks of nobody",
                format!("`{}` alone, which asks of *me* already", value.name()),
            );
        }
        if !Vocabulary::get().asks_someone(value.name()) {
            return cx.wrong(
                "asks of nobody",
                format!("`{}` asks of nobody", value.name()),
            );
        }
        cx.about(&self.who, value.def())
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptWord {
    kept: String,
}

impl WordDef for KeptWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.kept(&self.kept)
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InputWord {
    input: String,
}

impl WordDef for InputWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.input(&self.input)
    }
}

/// Why a step failed, as the steps in its `else` tell its failures apart.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Why {
    Declined,
    Refused,
    Blocked,
    Lost,
    CalledAway,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WhyWord {
    is: Why,
}

impl WordDef for WhyWord {
    fn lower(&self, cx: &mut Lowering) -> Expr {
        cx.why(self.is)
    }
}

/// Words that work one thing out of `of`.
macro_rules! of_words {
    ($($word:ident of $of:ty: |$cx:ident, $held:ident| $lowered:expr;)*) => {$(
        #[derive(JsonSchema, Clone, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $word {
            of: $of,
        }

        impl WordDef for $word {
            fn lower(&self, $cx: &mut Lowering) -> Expr {
                let $held = &self.of;
                $lowered
            }
        }
    )*};
}

of_words! {
    Round of Box<Formula>: |cx, of| Expr::Round { of: Box::new(cx.formula(of)) };
    Not of Box<Formula>: |cx, of| Expr::Not { of: Box::new(cx.formula(of)) };
    And of Vec<Formula>: |cx, of| Expr::All { of: of.iter().map(|part| cx.formula(part)).collect() };
    Or of Vec<Formula>: |cx, of| Expr::Any { of: of.iter().map(|part| cx.formula(part)).collect() };
}

/// Words that compare `a` and `b`, or work a number out of them.
macro_rules! pair_words {
    ($($word:ident as $expr:ident;)*) => {$(
        #[derive(JsonSchema, Clone, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $word {
            a: Box<Formula>,
            b: Box<Formula>,
        }

        impl WordDef for $word {
            fn lower(&self, cx: &mut Lowering) -> Expr {
                Expr::$expr {
                    a: Box::new(cx.formula(&self.a)),
                    b: Box::new(cx.formula(&self.b)),
                }
            }
        }
    )*};
}

pair_words! {
    Smaller as Min;
    Larger as Max;
    Equal as Equal;
    NotEqual as NotEqual;
    Less as Less;
    AtMost as AtMost;
    More as More;
    AtLeast as AtLeast;
    Add as Add;
    Subtract as Subtract;
    Multiply as Multiply;
    Divide as Divide;
}

/// Declares words that ask something of someone, whom `about` may name: what each holds, and what
/// it asks of `of`, which is nothing where that is whoever the flow is about.
macro_rules! asking_words {
    ($($word:ident { $($field:ident: $ty:ty),* $(,)? }
        => |$held:ident, $cx:ident, $of:ident| $asks:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, serde::Serialize, serde::Deserialize)]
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

            fn asks_someone() -> bool {
                true
            }
        }
    )*};
}

/// Declares words that ask of nobody: what each holds, and what it comes to.
macro_rules! plain_words {
    ($($word:ident { $($field:ident: $ty:ty),* $(,)? }
        => |$held:ident, $cx:ident| $asks:expr;)*) => {$(
        #[serde_with::skip_serializing_none]
        #[derive(schemars::JsonSchema, Clone, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $word {
            $(pub $field: $ty,)*
        }

        impl crate::core::script::WordDef for $word {
            fn lower(&self, $cx: &mut crate::core::script::Lowering) -> crate::core::script::Expr {
                let $held = self;
                $asks
            }
        }
    )*};
}

pub(crate) use {asking_words, plain_words};

//! What the game says to its players, in ICU MessageFormat: one catalog, `Messages`, a section
//! for each system that puts something into words, each message a `Phrase`. A sentence is always
//! one message, its arguments filled in by name, so its word order, plurals and casing belong to
//! the language it is written in rather than to the code that says it.

pub mod tags;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use formatjs_icu_messageformat::{IcuMessageFormat, Options, Part, Value};
use formatjs_icu_messageformat_parser::types::{
    MessageFormatElement, NumberSkeleton, NumberSkeletonOrStyle,
};
use formatjs_icu_messageformat_parser::{ArgumentKind, Parser, message_arguments};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::text::written_in_scope;
use crate::core::content::{
    BuiltOfRows, Content, ContentFile, ContentFolder, ContentProblem, ErrorPlace, FolderReader,
    GameText, LoadStep, Loading, RowCheck, SchemaMark, ThingRef,
};
use crate::core::text::{LineText, SpanText};
use crate::systems::input::map::InputAction;

/// Where every game keeps what it says otherwise than the starter's catalog, over which it is laid.
pub const MESSAGES_FILE: &str = "game.messages.json";

/// Registers the catalog and makes the one a game loads, in its locale, what
/// `Content::built::<Messages>()` reads.
pub fn content(registry: &mut crate::core::content::ContentRegistry) {
    registry
        .file::<Messages>()
        .builds(LoadStep::Files, localize);
}

/// The catalog of the game `content` is.
pub fn of(content: &Content) -> &Messages {
    content.built::<Messages>()
}

/// The catalog of the game `folder` holds, in its locale, read without the rest of the game: what
/// a client says while the game is still on its way.
pub fn read_alone(folder: Arc<dyn ContentFolder>) -> Option<Messages> {
    let reader = FolderReader::new(crate::systems::registry(), folder);
    let mut messages = Arc::unwrap_or_clone(reader.read::<Messages>(MESSAGES_FILE).ok()?);
    messages.sections_localize();
    Some(messages)
}

/// A locale, such as `en-US`: the language and region whose rules the catalog's plurals and
/// numbers follow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Locale(Arc<str>);

impl JsonSchema for Locale {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Locale".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "minLength": 2 })
    }
}

impl TryFrom<String> for Locale {
    type Error = String;

    fn try_from(tag: String) -> Result<Locale, String> {
        icu_locale_core::Locale::try_from_str(&tag)
            .map_err(|error| format!("{tag:?} is no locale ({error}): one such as \"en-US\""))?;
        Ok(Locale(tag.into()))
    }
}

impl Locale {
    /// What orders words as readers of the locale expect a list sorted by name to read.
    pub fn collator(&self) -> icu_collator::CollatorBorrowed<'static> {
        let locale = icu_locale_core::Locale::try_from_str(&self.0)
            .expect("a locale is read only from a tag that parses");
        icu_collator::Collator::try_new((&locale).into(), Default::default())
            .expect("the collation data built in covers every locale")
    }
}

impl From<Locale> for String {
    fn from(locale: Locale) -> String {
        locale.0.to_string()
    }
}

impl Default for Locale {
    fn default() -> Locale {
        Locale("und".into())
    }
}

/// One message the game says, in ICU MessageFormat: `Hello, {name}`,
/// `{count, plural, one {# stack} other {# stacks}}`. What says it fills its arguments through
/// the method its section declares for it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Phrase(
    // The catalog holds more than a thousand, and is read and handed on by value: wider, it takes
    // most of the stack of the thread that reads it.
    Arc<WrittenPhrase>,
);

#[derive(Clone)]
struct WrittenPhrase {
    source: Arc<str>,
    format: Arc<IcuMessageFormat>,
    /// What the message says when it takes no argument.
    plain: Option<Arc<str>>,
    /// Every thing the message names by reference, with what players read in its place.
    named: Arc<[NamedInText]>,
    locale: Locale,
}

/// A thing a message names, with what players read in its place.
type NamedInText = (ThingRef, String);

impl Phrase {
    /// The message `source` is, which may have no words yet.
    pub(crate) fn unfinished(source: String) -> Result<Phrase, String> {
        let Parsed {
            format,
            plain,
            named,
        } = parsed(&source)?;
        Ok(Phrase(Arc::new(WrittenPhrase {
            source: source.into(),
            format,
            plain,
            named,
            locale: Locale::default(),
        })))
    }

    /// What a message that takes no argument says.
    pub fn text(&self) -> &str {
        self.0.plain.as_deref().unwrap_or(&self.0.source)
    }

    /// What the message says with `arguments` filled in, as plain words.
    pub fn string(&self, arguments: Vec<(&'static str, Plain)>) -> String {
        let values = arguments
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.value()))
            .collect::<HashMap<_, Value<String>>>();
        self.0
            .format
            .format_to_string(&*self.0.locale.0, &values)
            .unwrap_or_else(|error| self.unsaid(&error))
    }

    /// What the message says with `arguments` filled in, as a line that keeps what styles them.
    pub fn line<N: Into<String>>(&self, arguments: Vec<(N, Rich)>) -> LineText {
        let mut values = arguments
            .into_iter()
            .map(|(name, value)| (name.into(), value.value()))
            .collect::<HashMap<_, Value<LineText>>>();
        if tags::any(self.0.format.get_ast()) {
            tags::functions(&mut values);
        }
        match self.0.format.format_to_parts(&*self.0.locale.0, &values) {
            Ok(parts) => tags::line(parts),
            Err(error) => LineText::plain(self.unsaid(&error)),
        }
    }

    /// What the message says with `arguments` filled in, part by part, for a caller that draws
    /// each argument its own way.
    pub fn parts<T: Clone>(&self, arguments: Vec<(&'static str, T)>) -> Vec<MessagePart<T>> {
        let values = arguments
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Value::Object(value)))
            .collect::<HashMap<_, Value<T>>>();
        match self.0.format.format_to_parts(&*self.0.locale.0, &values) {
            Ok(parts) => parts
                .into_iter()
                .map(|part| match part {
                    Part::Literal(words) => MessagePart::Words(words),
                    Part::Object(argument) => MessagePart::Argument(argument),
                })
                .collect(),
            Err(error) => vec![MessagePart::Words(self.unsaid(&error))],
        }
    }

    /// Checks that the message, at `pointer`, uses no argument but those `declared`, each only
    /// as its kind may be used, and no tag where it isn't `drawn` as a line.
    pub fn check(
        &self,
        pointer: &str,
        declared: &[(&str, &[ArgumentKind])],
        drawn: Drawn,
        cx: &mut RowCheck,
    ) {
        match drawn {
            Drawn::Plain if tags::any(self.0.format.get_ast()) => cx.error(
                pointer,
                "styles in plain text",
                "a style",
                "words alone: this text is shown plain and takes no styles",
            ),
            _ => self.check_unspoken(pointer, cx),
        }
        for (name, uses) in self.arguments() {
            let Some((_, allowed)) = declared.iter().find(|(known, _)| *known == name) else {
                cx.error(
                    pointer,
                    "unknown argument",
                    format!("{{{name}}}"),
                    takes(declared),
                );
                continue;
            };
            for used in uses.iter().filter(|used| !allowed.contains(used)) {
                cx.error(
                    pointer,
                    "argument misused",
                    format!("{{{name}}} used as {}", kind_name(*used)),
                    format!(
                        "{{{name}}} used as {}",
                        allowed
                            .iter()
                            .map(|kind| kind_name(*kind))
                            .collect::<Vec<_>>()
                            .join(" or ")
                    ),
                );
            }
        }
        for (name, format) in number_formats(self.0.format.get_ast()) {
            if !shown_whole(format) {
                cx.error(
                    pointer,
                    "number format not shown",
                    format!("{{{name}, number, ::…}} with an option the game leaves out"),
                    "a number format of digits, grouping, rounding, percent, currency or unit: write a sign or any other wording in the message itself",
                );
            }
        }
    }

    /// Refuses, at `pointer`, a pause in words that show whole rather than typed out.
    pub fn check_unspoken(&self, pointer: &str, cx: &mut RowCheck) {
        if tags::pauses(self.0.format.get_ast()) {
            cx.error(
                pointer,
                "pause in words shown whole",
                "a pause",
                "none: a pause only counts in a spoken line",
            );
        }
    }

    /// Every argument the message uses, and how it uses each.
    pub fn arguments(&self) -> Vec<(String, Vec<ArgumentKind>)> {
        message_arguments(self.0.format.get_ast())
            .into_iter()
            .map(|(name, uses)| (name, uses.into_iter().collect::<Vec<_>>()))
            .filter(|(_, uses)| *uses != [ArgumentKind::Tag])
            .collect()
    }

    /// What players read where the message names `thing`.
    pub fn called(&self, thing: &ThingRef) -> Option<&str> {
        let mut named = self.0.named.iter();
        named
            .find(|(known, _)| known == thing)
            .map(|(_, read)| read.as_str())
    }

    /// The message as it is written.
    pub fn source(&self) -> &str {
        &self.0.source
    }

    pub fn localize(&mut self, locale: &Locale) {
        Arc::make_mut(&mut self.0).locale = locale.clone();
    }

    /// What is said where the message could not be formatted: its own source, so the failure is
    /// seen rather than silent.
    fn unsaid(&self, error: &formatjs_icu_messageformat::Error) -> String {
        bevy::log::error!("message {:?} could not be said: {error}", self.0.source);
        self.0.source.to_string()
    }
}

impl TryFrom<String> for Phrase {
    type Error = String;

    fn try_from(source: String) -> Result<Phrase, String> {
        if source.trim().is_empty() {
            return Err("blank: a message the game says has words".to_owned());
        }
        Phrase::unfinished(source)
    }
}

impl From<Phrase> for String {
    fn from(phrase: Phrase) -> String {
        written_in_scope(&phrase.0.source)
    }
}

impl PartialEq for Phrase {
    fn eq(&self, other: &Phrase) -> bool {
        self.0.source == other.0.source
            && self.0.named == other.0.named
            && self.0.locale == other.0.locale
    }
}

impl fmt::Debug for Phrase {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self.0.source)
    }
}

impl JsonSchema for Phrase {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Phrase".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = schemars::json_schema!({ "type": "string", "minLength": 1 });
        SchemaMark::Words.set(&mut schema, true);
        SchemaMark::Refers.set(&mut schema, true);
        schema
    }
}

/// How a message is shown: as plain words, or as a line that keeps what styles them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Plain,
    Line,
}

/// A section of the catalog: what its messages may take, and the locale they are said in.
pub trait Section: Sized {
    /// Every message of the section, in its order.
    fn declared() -> Vec<DeclaredMessage>;
    fn check(&self, at: &str, cx: &mut RowCheck);
    fn localize(&mut self, locale: &Locale);
}

/// A message of the catalog as the code that says it declares it.
#[derive(Clone, Debug)]
pub struct DeclaredMessage {
    pub name: &'static str,
    /// The arguments it takes, by name.
    pub takes: Vec<(&'static str, ArgumentHolds)>,
    pub drawn: Drawn,
}

/// What an argument of a message holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgumentHolds {
    Number,
    Text,
    Line,
}

impl ArgumentHolds {
    /// How a message says the argument `name` in the plainest way, as it is written between its
    /// braces.
    pub fn said(self, name: &str) -> String {
        match self {
            ArgumentHolds::Number => format!("{name}, number"),
            ArgumentHolds::Text | ArgumentHolds::Line => name.to_owned(),
        }
    }

    fn uses(self) -> &'static [ArgumentKind] {
        match self {
            ArgumentHolds::Number => Number::USES,
            ArgumentHolds::Text => Text::USES,
            ArgumentHolds::Line => Line::USES,
        }
    }
}

impl DeclaredMessage {
    /// The message `source` is as this one, refused where the game would refuse it.
    pub fn read(&self, source: &str) -> Result<Phrase, String> {
        let phrase = Phrase::try_from(source.to_owned())?;
        let mut check = RowCheck::default();
        let takes: Vec<_> = self
            .takes
            .iter()
            .map(|(name, holds)| (*name, holds.uses()))
            .collect();
        phrase.check("", &takes, self.drawn, &mut check);
        match check.into_errors().into_iter().next() {
            Some(error) => Err(error.problem.to_string()),
            None => Ok(phrase),
        }
    }

    /// What `phrase` says in the place of this one with its arguments made up: 2 for a number, and
    /// for words what `named` gives for the argument's name, or that name itself.
    pub fn sample(&self, phrase: &Phrase, named: impl Fn(&str) -> Option<String>) -> LineText {
        self.sample_as(phrase, &named, None)
    }

    pub fn sample_forms(
        &self,
        phrase: &Phrase,
        named: impl Fn(&str) -> Option<String>,
    ) -> Vec<(String, LineText)> {
        let mut forms = Vec::new();
        forms_of(phrase.0.format.get_ast(), &mut forms);
        let filled = forms.into_iter().map(|(name, value)| {
            let said = self.sample_as(phrase, &named, Some((&name, &value)));
            (value, said)
        });
        filled.collect()
    }

    fn sample_as(
        &self,
        phrase: &Phrase,
        named: &impl Fn(&str) -> Option<String>,
        form: Option<(&str, &str)>,
    ) -> LineText {
        let made_up = self.takes.iter().map(|&(name, holds)| {
            let chosen = form.filter(|(of, _)| *of == name).map(|(_, value)| value);
            let words = chosen.map(str::to_owned).or_else(|| named(name));
            let words = words.unwrap_or_else(|| name.replace('_', " "));
            let value = match holds {
                ArgumentHolds::Number => {
                    let number = chosen.and_then(|value| value.parse().ok());
                    Number::from(number.unwrap_or(2_u32)).into()
                }
                ArgumentHolds::Text => Text::from(words).into(),
                ArgumentHolds::Line => Line::from(words).into(),
            };
            (name, value)
        });
        phrase.line(made_up.collect())
    }
}

/// What an argument of a message holds, and so how the message may use it.
pub trait ArgumentKindOf {
    const HOLDS: ArgumentHolds;
    const USES: &'static [ArgumentKind];
}

/// A number, which a message may say, count in a plural or format as it likes.
pub struct Number(Plain);

/// Words, which a message may say or choose by in a select.
pub struct Text(String);

/// Which way a change goes: what a message shows a change's sign by, in its own words, as
/// `{direction, select, down {−} other {+}}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    pub fn of<T: PartialOrd + Default>(change: T) -> Direction {
        if change < T::default() {
            Direction::Down
        } else {
            Direction::Up
        }
    }
}

/// A line that keeps what styles it (the name of an item, a key), which a message may only say.
pub struct Line(LineText);

impl ArgumentKindOf for Number {
    const HOLDS: ArgumentHolds = ArgumentHolds::Number;
    const USES: &'static [ArgumentKind] = &[ArgumentKind::Number];
}

impl ArgumentKindOf for Text {
    const HOLDS: ArgumentHolds = ArgumentHolds::Text;
    const USES: &'static [ArgumentKind] = &[ArgumentKind::Value, ArgumentKind::Select];
}

impl ArgumentKindOf for Line {
    const HOLDS: ArgumentHolds = ArgumentHolds::Line;
    const USES: &'static [ArgumentKind] = &[ArgumentKind::Value];
}

/// An argument of a message said as plain words.
pub enum Plain {
    Integer(i64),
    Unsigned(u64),
    Float(f64),
    Text(String),
}

/// A piece of a message said part by part: its own words, or one of the arguments it was given.
#[derive(Clone, Debug, PartialEq)]
pub enum MessagePart<T> {
    Words(String),
    Argument(T),
}

/// An argument of a message said as a line.
pub enum Rich {
    Plain(Plain),
    Line(LineText),
}

impl Plain {
    fn value<T>(self) -> Value<T> {
        match self {
            Plain::Integer(number) => Value::Integer(number),
            Plain::Unsigned(number) => Value::Unsigned(number),
            Plain::Float(number) => Value::Number(number),
            Plain::Text(text) => Value::String(text),
        }
    }
}

impl Rich {
    fn value(self) -> Value<LineText> {
        match self {
            Rich::Plain(plain) => plain.value(),
            Rich::Line(line) => Value::Object(line),
        }
    }
}

impl From<Number> for Plain {
    fn from(number: Number) -> Plain {
        number.0
    }
}

impl From<Text> for Plain {
    fn from(text: Text) -> Plain {
        Plain::Text(text.0)
    }
}

impl From<Number> for Rich {
    fn from(number: Number) -> Rich {
        Rich::Plain(number.0)
    }
}

impl From<Text> for Rich {
    fn from(text: Text) -> Rich {
        Rich::Plain(Plain::Text(text.0))
    }
}

impl From<Line> for Rich {
    fn from(line: Line) -> Rich {
        Rich::Line(line.0)
    }
}

macro_rules! numbers {
    ($($kind:ident: $($number:ty),+;)+) => {
        $($(
            impl From<$number> for Number {
                fn from(number: $number) -> Number {
                    Number(Plain::$kind(number.into()))
                }
            }
        )+)+
    };
}

numbers! {
    Integer: i8, i16, i32, i64;
    Unsigned: u8, u16, u32, u64;
    Float: f32, f64;
}

impl From<usize> for Number {
    fn from(number: usize) -> Number {
        Number(Plain::Unsigned(number as u64))
    }
}

impl From<Direction> for Text {
    fn from(direction: Direction) -> Text {
        Text(
            match direction {
                Direction::Up => "up",
                Direction::Down => "down",
            }
            .to_owned(),
        )
    }
}

impl From<&GameText> for Text {
    fn from(text: &GameText) -> Text {
        Text(text.to_string())
    }
}

impl From<GameText> for Text {
    fn from(text: GameText) -> Text {
        Text(text.into())
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Text {
        Text(text.to_owned())
    }
}

impl From<String> for Text {
    fn from(text: String) -> Text {
        Text(text)
    }
}

impl From<&String> for Text {
    fn from(text: &String) -> Text {
        Text(text.clone())
    }
}

impl From<&GameText> for Line {
    fn from(text: &GameText) -> Line {
        Line(LineText::plain(text.as_str()))
    }
}

impl From<LineText> for Line {
    fn from(line: LineText) -> Line {
        Line(line)
    }
}

impl From<SpanText> for Line {
    fn from(span: SpanText) -> Line {
        Line(span.into())
    }
}

impl From<InputAction> for Line {
    fn from(action: InputAction) -> Line {
        Line(SpanText::from(action).into())
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Line {
        Line(text.into())
    }
}

impl From<String> for Line {
    fn from(text: String) -> Line {
        Line(text.into())
    }
}

/// Declares a section of the catalog: a struct of messages, each with the arguments it takes.
/// A message listed bare takes none and is read as `&str`; `name(arg: Kind, …)` takes plain
/// arguments and is said as a `String`; `name[arg: Kind, …]` may take lines and is said as a
/// `LineText`. A kind is `Number`, `Text` or `Line`. Each message's doc is the one designers read.
macro_rules! messages {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$field_meta:meta])*
                $field:ident
                $(($($arg:ident: $kind:ident),+ $(,)?))?
                $([$($rich:ident: $rich_kind:ident),+ $(,)?])?
                $({$($part:ident),+ $(,)?})?
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(schemars::JsonSchema, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        #[schemars(transform = $crate::core::content::laid_as_group)]
        pub struct $name {
            $(
                $(#[$field_meta])*
                #[schemars(transform = $crate::core::content::SchemaMark::Explained.with(true))]
                $field: $crate::systems::messages::Phrase,
            )*
        }

        impl $name {
            $(
                $crate::systems::messages::phrase_method!(
                    $(#[$field_meta])* $field
                    $(($($arg: $kind),+))?
                    $([$($rich: $rich_kind),+])?
                    $({$($part),+})?
                );
            )*
        }

        impl $crate::systems::messages::Section for $name {
            fn declared() -> Vec<$crate::systems::messages::DeclaredMessage> {
                vec![$(
                    $crate::systems::messages::DeclaredMessage {
                        name: stringify!($field),
                        takes: vec![
                            $($((
                                stringify!($arg),
                                <$crate::systems::messages::$kind as
                                    $crate::systems::messages::ArgumentKindOf>::HOLDS,
                            )),+)?
                            $($((
                                stringify!($rich),
                                <$crate::systems::messages::$rich_kind as
                                    $crate::systems::messages::ArgumentKindOf>::HOLDS,
                            )),+)?
                            $($((
                                stringify!($part),
                                <$crate::systems::messages::Line as
                                    $crate::systems::messages::ArgumentKindOf>::HOLDS,
                            )),+)?
                        ],
                        drawn: $crate::systems::messages::drawn!($([$($rich),+])?),
                    },
                )*]
            }

            fn check(&self, at: &str, cx: &mut $crate::core::content::RowCheck) {
                $(
                    self.$field.check(
                        &format!("{at}/{}", stringify!($field)),
                        &[
                            $($((
                                stringify!($arg),
                                <$crate::systems::messages::$kind as
                                    $crate::systems::messages::ArgumentKindOf>::USES,
                            )),+)?
                            $($((
                                stringify!($rich),
                                <$crate::systems::messages::$rich_kind as
                                    $crate::systems::messages::ArgumentKindOf>::USES,
                            )),+)?
                            $($((
                                stringify!($part),
                                <$crate::systems::messages::Line as
                                    $crate::systems::messages::ArgumentKindOf>::USES,
                            )),+)?
                        ],
                        $crate::systems::messages::drawn!($([$($rich),+])?),
                        cx,
                    );
                )*
            }

            fn localize(&mut self, locale: &$crate::systems::messages::Locale) {
                $(self.$field.localize(locale);)*
            }
        }
    };
}

macro_rules! phrase_method {
    ($(#[$meta:meta])* $field:ident) => {
        $(#[$meta])*
        pub fn $field(&self) -> &str {
            self.$field.text()
        }
    };
    ($(#[$meta:meta])* $field:ident ($($arg:ident: $kind:ident),+)) => {
        $(#[$meta])*
        pub fn $field(&self, $($arg: impl Into<$crate::systems::messages::$kind>),+) -> String {
            self.$field.string(vec![$((
                stringify!($arg),
                $crate::systems::messages::Plain::from($arg.into()),
            )),+])
        }
    };
    ($(#[$meta:meta])* $field:ident [$($arg:ident: $kind:ident),+]) => {
        $(#[$meta])*
        pub fn $field(
            &self,
            $($arg: impl Into<$crate::systems::messages::$kind>),+
        ) -> $crate::core::text::LineText {
            self.$field.line(vec![$((
                stringify!($arg),
                $crate::systems::messages::Rich::from($arg.into()),
            )),+])
        }
    };
    ($(#[$meta:meta])* $field:ident {$($arg:ident),+}) => {
        $(#[$meta])*
        pub fn $field<T: Clone>(
            &self,
            $($arg: T),+
        ) -> Vec<$crate::systems::messages::MessagePart<T>> {
            self.$field.parts(vec![$((stringify!($arg), $arg)),+])
        }
    };
}

/// How a message is shown, by the arguments it is declared to take as lines.
macro_rules! drawn {
    () => {
        $crate::systems::messages::Drawn::Plain
    };
    ([$($rich:ident),+]) => {
        $crate::systems::messages::Drawn::Line
    };
}

pub(crate) use {drawn, messages, phrase_method};

macro_rules! catalog {
    ($($section:ident: $ty:ty),+ $(,)?) => {
        /// What the game says to its players, in the locale its plurals and numbers follow: a
        /// section for each system that puts something into words.
        #[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Messages {
            /// The language and region whose rules plurals and numbers follow, such as `en-US`.
            pub locale: Locale,
            $(pub $section: $ty,)+
        }

        impl Messages {
            /// Every message of the catalog under the name of its section, in their order.
            pub fn declared() -> Vec<(&'static str, Vec<DeclaredMessage>)> {
                vec![$((stringify!($section), <$ty as Section>::declared()),)+]
            }

            fn sections_check(&self, cx: &mut RowCheck) {
                $(Section::check(&self.$section, concat!("/", stringify!($section)), cx);)+
            }

            fn sections_localize(&mut self) {
                let locale = self.locale.clone();
                $(Section::localize(&mut self.$section, &locale);)+
            }
        }
    };
}

use crate::systems::*;

catalog! {
    interface: interface::InterfaceMessages,
    time: duration::TimeMessages,
    stat: stat::StatMessages,
    quest: quest::QuestMessages,
    dialogue: dialogue::DialogueMessages,
    item: item::ItemMessages,
    resource: resource::ResourceMessages,
    prompt: prompt::PromptMessages,
    crafting: crafting::CraftingMessages,
    command: command::CommandMessages,
    save: save::SaveMessages,
    requests: social_request::RequestMessages,
    friends: friend::FriendMessages,
    mail: mail::MailMessages,
    party: party::PartyMessages,
    chat: chat::ChatMessages,
    marks: attention::MarkMessages,
    controls: input::map::ActionMessages,
    mount: mount::MountMessages,
    skill: skill::SkillMessages,
    instance: area_instance::InstanceMessages,
    deliver: item::deliver::DeliverMessages,
    trade: trade::TradeMessages,
    market: market::MarketMessages,
    status: status::StatusMessages,
    condition: requirement::ConditionMessages,
    class: class::ClassMessages,
    shop: shop::ShopMessages,
    equipment: equipment::EquipmentMessages,
    belongings: belongings::BelongingsMessages,
    screen: screen::ScreenMessages,
    settings: settings::SettingsMessages,
    input: input::InputMessages,
    hud: hud::HudMessages,
    terminal: terminal::TerminalMessages,
    history: history::HistoryMessages,
    notification: notification::NotificationMessages,
    map: area_map::MapMessages,
    emote: emote::EmoteMessages,
    actor: actor::ActorMessages,
    player: player::PlayerMessages,
    combat: combat::CombatMessages,
    control: status::traits::ControlMessages,
    movement: movement::displace::MovementMessages,
    look: actor::model_editor::LookMessages,
    characters: screen::characters::CharacterMessages,
}

impl ContentFile for Messages {
    const TABLE: &'static str = "messages";
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        self.sections_check(cx);
        self.controls.check_length(cx);
        self.chat.check_length(cx);
    }
}

impl BuiltOfRows for Messages {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        BTreeMap::from([("messages".to_owned(), format!("{self:?}"))])
    }
}

fn localize(loading: &mut Loading) {
    if !loading.any_differ::<Messages>() {
        loading.keep_built::<Messages>();
        return;
    }
    let content = loading.content();
    let others: Vec<String> = content
        .table::<Messages>()
        .iter()
        .map(|(id, _)| id.path(&content).to_owned())
        .filter(|path| path != MESSAGES_FILE)
        .collect();
    for path in others {
        loading.file_error(
            &path,
            ErrorPlace::WholeFile,
            ContentProblem::new(
                "file the engine never reads",
                &path,
                format!("the game's words at {MESSAGES_FILE} alone"),
            ),
        );
    }
    let Some(messages) = content
        .table::<Messages>()
        .id_of(MESSAGES_FILE)
        .and_then(|id| content.table::<Messages>().get(id))
    else {
        loading.built_none::<Messages>();
        return;
    };
    let mut messages = messages.clone();
    messages.sections_localize();
    loading.built(messages);
}

fn takes(declared: &[(&str, &[ArgumentKind])]) -> String {
    if declared.is_empty() {
        return "no argument: this message takes none".to_owned();
    }
    let names: Vec<String> = declared
        .iter()
        .map(|(name, _)| format!("{{{name}}}"))
        .collect();
    format!("one of {}", names.join(", "))
}

/// Every number a message formats by a skeleton, by the name of its argument.
fn number_formats(ast: &[MessageFormatElement]) -> Vec<(&str, &NumberSkeleton)> {
    ast.iter()
        .flat_map(|element| match element {
            MessageFormatElement::Number(number) => match &number.style {
                Some(NumberSkeletonOrStyle::Skeleton(skeleton)) => {
                    vec![(number.value.as_str(), skeleton)]
                }
                _ => Vec::new(),
            },
            MessageFormatElement::Select(select) => select
                .options
                .values()
                .flat_map(|option| number_formats(&option.value))
                .collect(),
            MessageFormatElement::Plural(plural) => plural
                .options
                .values()
                .flat_map(|option| number_formats(&option.value))
                .collect(),
            MessageFormatElement::Tag(tag) => number_formats(&tag.children),
            _ => Vec::new(),
        })
        .collect()
}

fn forms_of(ast: &[MessageFormatElement], forms: &mut Vec<(String, String)>) {
    let mut add = |name: &str, value: &str| {
        let form = (name.to_owned(), value.to_owned());
        if !forms.contains(&form) {
            forms.push(form);
        }
    };
    for element in ast {
        let within: Vec<_> = match element {
            MessageFormatElement::Select(select) => {
                for value in select.options.keys() {
                    add(&select.value, value);
                }
                select
                    .options
                    .values()
                    .map(|option| &option.value)
                    .collect()
            }
            MessageFormatElement::Plural(plural) => {
                add(&plural.value, "1");
                add(&plural.value, "2");
                plural
                    .options
                    .values()
                    .map(|option| &option.value)
                    .collect()
            }
            _ => Vec::new(),
        };
        for ast in within {
            let mut held = Vec::new();
            forms_of(ast, &mut held);
            for (name, value) in held {
                add(&name, &value);
            }
        }
    }
}

/// Whether a player sees all `skeleton` asks for: the formatter says a number with its digits,
/// grouping, rounding and style, and leaves out every other option a skeleton may set.
fn shown_whole(skeleton: &NumberSkeleton) -> bool {
    let mut unshown = skeleton.parsed_options.clone();
    let base = &mut unshown.base;
    base.style = None;
    base.currency = None;
    base.unit = None;
    base.use_grouping = None;
    base.minimum_integer_digits = None;
    base.minimum_fraction_digits = None;
    base.maximum_fraction_digits = None;
    base.trailing_zero_display = None;
    base.rounding_mode = None;
    unshown == Default::default()
}

fn kind_name(kind: ArgumentKind) -> &'static str {
    match kind {
        ArgumentKind::Value => "a value",
        ArgumentKind::Number => "a number or plural",
        ArgumentKind::DateTime => "a date or time",
        ArgumentKind::Select => "a select",
        ArgumentKind::Tag => "a tag",
    }
}

#[derive(Clone)]
struct Parsed {
    format: Arc<IcuMessageFormat>,
    plain: Option<Arc<str>>,
    named: Arc<[NamedInText]>,
}

/// Each text that parses is parsed once per process: a folder loads again on every edit, and
/// parsing a message also builds the format crate's whole table of named formats for it, which
/// costs more than the parse. A text that names things is another one once they are called
/// otherwise.
fn parsed(source: &str) -> Result<Parsed, String> {
    type Known = HashMap<(Arc<str>, Arc<[NamedInText]>), Parsed>;
    static PARSED: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    let (ast, named): (_, Arc<[NamedInText]>) = if tags::may_name(source) {
        let mut ast = read(source)?;
        let named = tags::called(&mut ast)?;
        (Some(ast), named.into())
    } else {
        (None, Arc::new([]))
    };
    let key = (source.into(), named.clone());
    let known = PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .cloned();
    if let Some(known) = known {
        return Ok(known);
    }
    let parsed = made_of(ast.map_or_else(|| read(source), Ok)?, named)?;
    PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, parsed.clone());
    Ok(parsed)
}

fn read(source: &str) -> Result<Vec<MessageFormatElement>, String> {
    Parser::new(source, Options::default_parser_options())
        .parse()
        .map_err(|error| unread(&error))
}

fn made_of(
    mut ast: Vec<MessageFormatElement>,
    named: Arc<[NamedInText]>,
) -> Result<Parsed, String> {
    tags::renamed(&mut ast)?;
    let format = IcuMessageFormat::from_ast(ast);
    if tags::any(format.get_ast()) {
        said_once(&format)?;
    }
    let plain = message_arguments(format.get_ast())
        .is_empty()
        .then(|| format.format_to_string("und", &HashMap::new()).ok())
        .flatten()
        .map(Arc::from);
    Ok(Parsed {
        format: Arc::new(format),
        plain,
        named,
    })
}

fn unread(error: &formatjs_icu_messageformat_parser::ParserError) -> String {
    format!("not ICU MessageFormat: {error}")
}

/// Says a message with tags once, each argument filled with a sample of what it is used as, so that
/// one that can't be said is refused rather than shown to a player as it is written.
fn said_once(format: &IcuMessageFormat) -> Result<(), String> {
    let mut values: HashMap<String, Value<LineText>> = message_arguments(format.get_ast())
        .into_iter()
        .map(|(name, uses)| {
            let number = uses.contains(&ArgumentKind::Number);
            let sample = if number {
                Value::Integer(1)
            } else {
                Value::String("…".to_owned())
            };
            (name, sample)
        })
        .collect();
    tags::functions(&mut values);
    format
        .format_to_parts("und", &values)
        .map(|_| ())
        .map_err(|error| format!("can't be said: {error}"))
}

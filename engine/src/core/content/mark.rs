//! The marks content's JSON Schema carries beside the standard keywords, telling a tool driven by
//! the schema what a value means where its type alone doesn't say: a unit, a count, a reference to
//! a file.

use std::sync::LazyLock;

use schemars::Schema;
use serde_json::Value;
use strum::{IntoStaticStr, VariantArray};

/// Each mark's key, in the order of the variants: the `x-` JSON Schema leaves to its users, then the
/// mark's word.
static KEYS: LazyLock<Vec<String>> = LazyLock::new(|| {
    SchemaMark::VARIANTS
        .iter()
        .map(|mark| format!("x-{}", mark.word()))
        .collect()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
pub enum SchemaMark {
    /// A number whatever takes the field refuses, and every one under it.
    Above,
    /// A media file of the kind it holds.
    Asset,
    /// A folder of media files of the kind it holds.
    AssetFolder,
    /// The word of one of the marks put over heads, as the game's settings hold them.
    Attention,
    /// The file of its own type a file holds only what differs from, kept beside its type's own
    /// fields.
    Base,
    /// What a field left blank stands for, in words.
    Blank,
    /// What each of the words a value may be is called where a designer picks it, by the word.
    Called,
    /// The name of a clip of a body.
    Clip,
    /// A colour.
    Color,
    /// What a formula comes to where a field takes one, as `ComesTo` words it.
    ComesTo,
    /// A condition a file states by itself: a formula asked of one character.
    Condition,
    /// A whole number counting something.
    Count,
    /// A field whose value in a default file reaches only the things that hold what the mark says,
    /// as [`super::DefaultFor`] words it.
    DefaultFor,
    /// The times a day is divided into, which begin and end at one another.
    DayTimes,
    /// The fields of a group of which only the thing a file describes, or what it is based on, can
    /// state one, and must state one at least.
    EitherOf,
    /// A field whose name and place leave unsaid what it does, however well it is named: what its
    /// page says under it is the first paragraph of its description. No other description reaches a
    /// designer.
    Explained,
    /// A field only the thing a file describes, or what it is based on, can state: no default file
    /// may.
    Essential,
    /// The name of a gesture bodies make.
    Gesture,
    /// The key of a group of a body's pieces.
    Group,
    /// What saves name a file by once it has moved, kept beside its type's own fields.
    Identity,
    /// The name of a joint of a body.
    Joint,
    /// Words said as a line, which may stand between tags and name values.
    Line,
    /// What a line can wear or hold, where not every style and pause.
    LineTakes,
    /// What a thing that lacks the field is said to need, where the field's name isn't the name of
    /// something: *a thickness* for how *thick* it is.
    Lacked,
    /// How an object is laid over the one below it, as [`super::How`] words it.
    Lays,
    /// A field a file may say otherwise than what it is laid over and never take away, as whatever
    /// lacks it is open to more than what holds it.
    Kept,
    /// The least a number may be where whatever takes the field refuses less than its type holds.
    Least,
    /// What a player chooses of a body's look.
    LookOption,
    /// The name of a move bodies make.
    Move,
    /// A name others refer to it by.
    Name,
    /// A field where `null` is a value of its own, that there is none, rather than what leaves it to
    /// something else to say.
    NoneSaid,
    /// A kind of row a list holds one of at most, where a row says by its one key which kind it is.
    Once,
    /// Parameters filled by whoever plays what declares them.
    ParamFill,
    /// What a thing says of its own over the same of what it is made of, `null` taking it off.
    Over,
    /// Parameters keyed by those the file in the sibling field it holds declares.
    ParamsOf,
    /// How a file takes what it is based on, which one based on nothing says nothing of.
    OfBase,
    /// Something a thing may have, offered by name until it has it.
    Part,
    /// The key of one of a body's pieces.
    Piece,
    /// A place in the world.
    Place,
    /// The name of anything a body plays.
    Play,
    /// A position on the ground.
    Pos,
    /// Text that runs on over several lines.
    Prose,
    /// Something a thing may have, whose empty place its page shows from the start.
    Ready,
    /// A rectangle on the ground.
    Rect,
    /// Words that may name a thing of the game by reference, as [`super::ThingRef`] writes one.
    Refers,
    /// A part of the surface of a body.
    Region,
    /// The name of one of the roles an account may hold, as the game's settings list them.
    Role,
    /// A condition of the sky: a formula that asks only about the hour, the times of day and the
    /// weather.
    SkyCondition,
    /// A number, or a formula, that is a part of a whole: 1 is all of it, 0.5 half.
    Share,
    /// A place on a body something is worn.
    Slot,
    /// What a value nothing states yet starts as when a thing is given it, where the least its type
    /// allows would be refused or show nothing.
    Start,
    /// A number told at every step of something, a rank of a skill or a level of a class: one for all
    /// of them, or a list with one for each.
    Steps,
    /// Something listed that its page lays as the row of a table, a column for each of its fields.
    Tabled,
    /// A reference to a file of the table it holds.
    Table,
    /// The name of one of the game's times of day.
    TimeOfDay,
    /// What a yes or no says beside the box ticked for yes, in place of its two answers.
    Ticked,
    /// The key of a paint of a body.
    Tint,
    /// The unit of a number, as it holds it.
    Unit,
    /// A field whose value says by itself what it is, so nothing names it where it stands in a line
    /// with others.
    Unnamed,
    /// A list whose order means nothing.
    Unordered,
    /// Where something of a node of a script leads, which its page tells beside it.
    Wire,
    /// Words a player reads: the text itself, or every text a list or a map holds.
    Words,
    /// What files name a row of the game's rules by, kept beside its type's own fields.
    Word,
}

impl SchemaMark {
    /// The key the mark has in a schema.
    pub fn key(self) -> &'static str {
        &KEYS[self as usize]
    }

    /// The mark's name, as a word for it.
    pub fn word(self) -> &'static str {
        self.into()
    }

    /// The mark whose key is `key`.
    pub fn of_key(key: &str) -> Option<SchemaMark> {
        SchemaMark::VARIANTS
            .iter()
            .copied()
            .find(|mark| mark.key() == key)
    }

    /// The first mark `schema` carries that tells what a value is. The others tell how files make
    /// one, who reads it or how a field of it is offered, whatever it is.
    pub fn first_on(schema: &Value) -> Option<SchemaMark> {
        schema
            .as_object()?
            .keys()
            .filter_map(|key| SchemaMark::of_key(key))
            .find(|mark| !mark.of_laying() && !mark.of_offering() && *mark != SchemaMark::Words)
    }

    /// Whether the mark says how a field is offered to whoever edits it.
    fn of_offering(self) -> bool {
        matches!(
            self,
            SchemaMark::Above
                | SchemaMark::Blank
                | SchemaMark::Called
                | SchemaMark::ComesTo
                | SchemaMark::Explained
                | SchemaMark::Lacked
                | SchemaMark::Least
                | SchemaMark::LineTakes
                | SchemaMark::Once
                | SchemaMark::Part
                | SchemaMark::Prose
                | SchemaMark::Ready
                | SchemaMark::Refers
                | SchemaMark::Share
                | SchemaMark::Start
                | SchemaMark::Steps
                | SchemaMark::Tabled
                | SchemaMark::Ticked
                | SchemaMark::Unnamed
                | SchemaMark::Unordered
        )
    }

    /// Whether the mark says how a file is laid over others, which changes what a file means and
    /// not only how it is edited.
    pub(super) fn of_laying(self) -> bool {
        matches!(
            self,
            SchemaMark::Lays
                | SchemaMark::EitherOf
                | SchemaMark::Essential
                | SchemaMark::Kept
                | SchemaMark::DefaultFor
                | SchemaMark::NoneSaid
                | SchemaMark::Over
        )
    }

    /// What `schema` holds under the mark.
    pub fn on(self, schema: &Value) -> Option<&Value> {
        schema.get(self.key())
    }

    /// Whether `schema` carries the mark.
    pub fn is_on(self, schema: &Value) -> bool {
        self.on(schema).is_some()
    }

    /// What `schema` holds under the mark, where it is words.
    pub fn text_on(self, schema: &Value) -> Option<&str> {
        self.on(schema).and_then(Value::as_str)
    }

    /// Marks `schema` with `value`.
    pub fn set(self, schema: &mut Schema, value: impl Into<Value>) {
        schema.insert(self.key().to_owned(), value.into());
    }

    /// Marks `schema`, an object, with `value`.
    pub fn put(self, schema: &mut Value, value: impl Into<Value>) {
        if let Some(object) = schema.as_object_mut() {
            object.insert(self.key().to_owned(), value.into());
        }
    }

    /// Marks a type's or a field's schema with `value`, as a derive's `transform`.
    pub fn with(self, value: impl Into<Value>) -> impl FnMut(&mut Schema) {
        let value = value.into();
        move |schema: &mut Schema| self.set(schema, value.clone())
    }
}

/// Marks a type whose values are words with what each is `called`, as a derive's `transform`.
pub fn called(words: &'static [(&'static str, &'static str)]) -> impl FnMut(&mut Schema) {
    let called = words
        .iter()
        .map(|&(word, called)| (word, Value::from(called)));
    SchemaMark::Called.with(called.collect::<Value>())
}

pub fn a_word_is(called: &'static str) -> impl FnMut(&mut Schema) {
    move |schema: &mut Schema| {
        let kinds = schema.get_mut("oneOf").and_then(Value::as_array_mut);
        let words = kinds.into_iter().flatten().filter_map(Value::as_object_mut);
        for words in words.filter(|kind| kind.contains_key("enum")) {
            words.insert("title".to_owned(), called.into());
        }
    }
}

/// Marks a type whose values are two numbers, each with its unit, as a derive's `transform`.
pub fn each_in(first: &'static str, second: &'static str) -> impl FnMut(&mut Schema) {
    move |schema: &mut Schema| {
        let Some(number) = schema.remove("items") else {
            return;
        };
        let ends = [first, second].map(|unit| {
            let mut end = Schema::try_from(number.clone()).unwrap_or_default();
            SchemaMark::Unit.set(&mut end, Value::from(unit));
            end.to_value()
        });
        schema.insert("prefixItems".to_owned(), Value::from(ends.to_vec()));
    }
}

/// Marks a map whose keys name content of the type `Row`, as a derive's `transform`.
pub fn keyed_by<Row: super::ContentFile>(schema: &mut Schema) {
    let mut keys = Value::Object(serde_json::Map::new());
    SchemaMark::Table.put(&mut keys, Row::TABLE);
    schema.insert("propertyNames".to_owned(), keys);
}

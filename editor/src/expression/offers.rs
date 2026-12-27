//! What can stand at the caret of a line: the words, names and signs that fit there, each as its
//! signature, and nothing of a kind the place doesn't take.

use std::ops::Range;

use engine::core::content::{SchemaMark, name_of};
use engine::core::script::{ComesTo, Gives, ValueType, Vocabulary, WordForm};
use serde_json::Value;
use ui::egui::Color32;
use ui::ink;
use ui::signature::{Parameter, Signature, ValueKind};

use super::comes::Comes;
use super::read::WHO;
use super::words::{IS, NO, Shape, Words, YES, asks_someone, spaced};
use super::write::{during, name_typed, thing_typed};
use super::{Itself, Names, ValueHere, ValueIs, read};
use crate::lists::one_of_kind;
use crate::schema::{self, SchemaKind};

/// A way to go on at the caret: what stands in place of the stretch being typed, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub signature: Signature,
    pub means: String,
    pub types: String,
}

/// The ways to go on at `caret`, a byte of `line`, and the stretch each would replace: what goes on
/// with what is begun there, or everything that can stand there where `all` is asked for.
pub fn offers(line: &str, caret: usize, names: &Names, all: bool) -> (Range<usize>, Vec<Offer>) {
    let caret = caret.min(line.len());
    let before = &line[..caret];
    let begins = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(before.len(), |(at, _)| at);
    let stretch = begins..caret;
    let begun = before[begins..].to_lowercase();
    if begun.starts_with(|c: char| c.is_ascii_digit()) {
        return (stretch, Vec::new());
    }
    let offering = Offering {
        names,
        words: Words::get(),
    };
    let around = Around::of(&before[..begins]);
    let place = offering.place(&around);
    if begun.is_empty() && !all && !(around.in_a_call() && place.is_a_pick()) {
        return (stretch, Vec::new());
    }
    let mut offered = offering.at(&place, &begun);
    offered.retain(|offer| {
        let name = offer.signature.name.trim_start_matches('"').to_lowercase();
        name.starts_with(&begun) && offer.types.to_lowercase() != begun
    });
    if !begun.is_empty() {
        offered.extend(offering.times_of_day(&place, &begun));
    }
    if place.is_a_pick() {
        let closes = offering.after(&around, &line[caret..]);
        for offer in offered.iter_mut().filter(|offer| offer.is_whole()) {
            offer.types.push_str(&closes);
        }
    }
    (stretch, offered)
}

impl Offer {
    /// Whether what it types is a value as it stands, with no brackets to fill in.
    fn is_whole(&self) -> bool {
        !self.types.ends_with(['(', ' '])
    }
}

/// What the place at the caret takes.
enum Place {
    /// An expression that comes to what it takes: to anything, where it doesn't say.
    Value(Option<ComesTo>),
    /// A thing of a kind, or where it says so a value that names one.
    Thing {
        table: String,
        or_value: bool,
    },
    /// One of the words a field is one of, each as it is typed.
    Said(Vec<String>),
    /// A value that goes by its name, one of these, each with the kind of value it takes.
    Named(Vec<(String, Option<ValueKind>)>),
    /// One of the game's times of day.
    Time,
    YesOrNo,
    /// What follows a value that is whole, `left` being what it comes to.
    Sign {
        left: Comes,
        takes: Option<ComesTo>,
    },
    /// A name nothing lists.
    Free,
}

impl Place {
    /// Whether it is filled by picking one of a few, rather than by a number or a test one works
    /// out: those are listed as soon as the caret comes to them.
    fn is_a_pick(&self) -> bool {
        match self {
            Place::Value(None) | Place::Named(_) | Place::Sign { .. } | Place::Free => false,
            Place::Value(Some(takes)) => {
                let worked_out = [ValueType::Boolean, ValueType::Number, ValueType::Text];
                let any = |ty: &ValueType| worked_out.iter().any(|one| one.accepts(*ty));
                !takes.types.iter().any(any)
            }
            Place::Thing { .. } | Place::Said(_) | Place::Time | Place::YesOrNo => true,
        }
    }
}

/// The brackets a place on a line stands in, from the outermost in, and what stands before it.
struct Around<'l> {
    before: &'l str,
    /// Each with the word before it, none where it groups a value.
    brackets: Vec<Bracket<'l>>,
}

struct Bracket<'l> {
    word: &'l str,
    opens: usize,
    /// Which of the values between its commas the place stands in, and where that one begins.
    nth: usize,
    begins: usize,
    /// Where the first of them ends, once another follows it.
    first_ends: Option<usize>,
}

impl<'l> Around<'l> {
    fn of(before: &'l str) -> Around<'l> {
        let mut brackets: Vec<Bracket> = Vec::new();
        let mut quoted = false;
        for (at, c) in before.char_indices() {
            match c {
                '"' => quoted = !quoted,
                _ if quoted => {}
                '(' => brackets.push(Bracket {
                    word: last_word(&before[..at]),
                    opens: at,
                    nth: 0,
                    begins: at + 1,
                    first_ends: None,
                }),
                ')' => {
                    brackets.pop();
                }
                ',' => {
                    if let Some(within) = brackets.last_mut() {
                        within.nth += 1;
                        within.begins = at + 1;
                        within.first_ends.get_or_insert(at);
                    }
                }
                _ => {}
            }
        }
        Around { before, brackets }
    }

    /// What stands around the innermost bracket.
    fn outside(&self) -> Option<Around<'l>> {
        let innermost = self.brackets.last()?;
        Some(Around::of(&self.before[..innermost.opens]))
    }

    /// What stands before the place within the value it belongs to.
    fn value(&self) -> &'l str {
        let begins = self.brackets.last().map_or(0, |within| within.begins);
        &self.before[begins..]
    }

    /// The first of the values in the innermost bracket, once another follows it.
    fn first(&self) -> Option<&'l str> {
        let within = self.brackets.last()?;
        Some(&self.before[within.opens + 1..within.first_ends?])
    }

    fn in_a_call(&self) -> bool {
        (self.brackets.last()).is_some_and(|within| !within.word.is_empty())
    }
}

/// A word or a sign of a line, brackets and what stands in them being part of the value they are
/// of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Value,
    /// `and`, `or` or `not`.
    Joins,
    Compares,
    /// `==` or `!=`, which compare values of any one kind.
    Equals,
    Counts,
    Is,
}

/// The pieces of `value`, each with where it begins and ends.
fn pieces(value: &str) -> Vec<(Piece, Range<usize>)> {
    let mut pieces: Vec<(Piece, Range<usize>)> = Vec::new();
    let mut letters = value.char_indices().peekable();
    let mut deep = 0;
    let mut quoted = false;
    while let Some((at, c)) = letters.next() {
        let mut ends = at + c.len_utf8();
        let whole = deep == 0 && !quoted;
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' => deep += 1,
            ')' => deep -= 1,
            _ => {}
        }
        if !whole || matches!(c, '"' | '(' | ')') {
            match pieces.last_mut() {
                Some((Piece::Value, range)) => range.end = ends,
                _ => pieces.push((Piece::Value, at..ends)),
            }
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let piece = if c.is_alphanumeric() || c == '_' {
            while let Some((next, more)) = letters.peek().copied()
                && (more.is_alphanumeric() || more == '_' || more == '.')
            {
                ends = next + more.len_utf8();
                letters.next();
            }
            match &value[at..ends] {
                "and" | "or" | "not" => Piece::Joins,
                IS => Piece::Is,
                _ => Piece::Value,
            }
        } else {
            let paired = letters.next_if(|(_, next)| *next == '=');
            if let Some((next, _)) = paired {
                ends = next + 1;
            }
            match (c, paired) {
                ('=' | '!', Some(_)) | ('≠', _) => Piece::Equals,
                ('<' | '>' | '≤' | '≥', _) => Piece::Compares,
                _ => Piece::Counts,
            }
        };
        pieces.push((piece, at..ends));
    }
    pieces
}

struct Offering<'a> {
    names: &'a Names<'a>,
    words: &'static Words,
}

impl Offering<'_> {
    fn place(&self, around: &Around) -> Place {
        let (place, value) = self.filled(around);
        match place {
            Place::Value(takes) => self.within(value, takes),
            place => place,
        }
    }

    /// What the whole value the place belongs to fills, and what of it stands before the place.
    fn filled<'l>(&self, around: &Around<'l>) -> (Place, &'l str) {
        let value = around.value();
        let Some(within) = around.brackets.last() else {
            return (Place::Value(self.names.takes.clone()), value);
        };
        if within.word.is_empty() {
            let outside = around.outside();
            let place = outside.map_or(Place::Free, |outside| self.place(&outside));
            return (place, value);
        }
        self.parameter(within, around.first(), value)
    }

    /// What a value in the brackets of a word fills: by its place among them, or by the name it goes
    /// by.
    fn parameter<'l>(
        &self,
        within: &Bracket,
        first: Option<&str>,
        value: &'l str,
    ) -> (Place, &'l str) {
        let word = within.word;
        let whom = || (self.of_whom(), value);
        if self.words.by_field(word, true).is_some() {
            return if within.nth == 0 {
                whom()
            } else {
                (Place::Free, value)
            };
        }
        let Some(shape) = self.words.shape(word) else {
            return (Place::Free, value);
        };
        let asks = asks_someone(word) && self.names.itself != Itself::Unsaid;
        let (takes, keyed): (&[&str], &[&str]) = match shape.form {
            WordForm::Call { takes, keyed } => (takes, keyed),
            WordForm::CallIs { takes, .. } => (takes, &[]),
            WordForm::CallOfOne { of, takes } => {
                return self.of_one(word, (of, takes), (within.nth, first), value);
            }
            _ => return (Place::Free, value),
        };
        if asks && within.nth == 0 {
            return whom();
        }
        let nth = within.nth - usize::from(asks);
        let named = takes.iter().chain(keyed).find_map(|field| {
            let (key, rest) = split_key(value)?;
            (key == *field).then_some((*field, rest))
        });
        if let Some((field, rest)) = named {
            return self.of_field(word, field, 0, rest);
        }
        match (takes.get(nth), takes) {
            (Some(field), _) => self.of_field(word, field, 0, value),
            (None, [only]) if self.words.is_block(word, only) => {
                self.of_field(word, only, nth, value)
            }
            (None, _) => {
                let named = keyed.iter().map(|field| {
                    let kinds = self.kinds(field, self.words.field(word, field));
                    ((*field).to_owned(), kinds.into_iter().next())
                });
                (Place::Named(named.collect()), value)
            }
        }
    }

    /// What the `nth` value of a word asked of one of the fields `of` fills, `first` being the first
    /// of its values once there is another.
    fn of_one<'l>(
        &self,
        word: &str,
        (of, takes): (&[&str], &[&str]),
        (nth, first): (usize, Option<&str>),
        value: &'l str,
    ) -> (Place, &'l str) {
        let is_block = |field: &&&str| self.words.is_block(word, field);
        let (Some(plain), Some(block)) = (
            of.iter().find(|field| !is_block(field)),
            of.iter().find(is_block),
        ) else {
            return (Place::Free, value);
        };
        let Some(first) = first else {
            // What is asked itself, or the one it is asked of.
            let mut taken = self.words.comes_to(word, plain).unwrap_or_default();
            taken.types.push(ValueType::Actor);
            return (Place::Value(Some(taken)), value);
        };
        if self.comes(first).fits(&[ValueType::Actor]) {
            return self.of_field(word, block, nth - 1, value);
        }
        match takes.get(nth - 1) {
            Some(field) => self.of_field(word, field, 0, value),
            None => (Place::Free, value),
        }
    }

    fn of_whom(&self) -> Place {
        Place::Value(
            (self.words.about()).and_then(|(about, who, _)| self.words.comes_to(about, who)),
        )
    }

    /// What the `nth` value of the field `field` of `word` fills.
    fn of_field<'l>(
        &self,
        word: &str,
        field: &str,
        nth: usize,
        value: &'l str,
    ) -> (Place, &'l str) {
        let root = self.words.root;
        let held = self.words.field(word, field);
        if !self.words.is_block(word, field) {
            return (self.of_shape(held), value);
        }
        let fields = schema::properties(schema::non_null(root, held));
        if let Some((key, rest)) = split_key(value)
            && let Some((_, shape)) = fields.iter().find(|(name, _)| **name == key)
        {
            return (self.of_shape(shape), rest);
        }
        match fields.first() {
            Some((name, shape)) if nth == 0 => (self.of_shape(shape), value),
            _ => {
                let named = fields.iter().skip(1).map(|(name, shape)| {
                    let kinds = self.kinds(name, shape);
                    ((*name).clone(), kinds.into_iter().next())
                });
                (Place::Named(named.collect()), value)
            }
        }
    }

    fn of_shape(&self, held: &Value) -> Place {
        let root = self.words.root;
        let shape = schema::non_null(root, held);
        if std::ptr::eq(shape, self.words.whole) {
            return Place::Value(schema::comes_to(root, held));
        }
        if let Some(table) = schema::table_of(shape) {
            return Place::Thing {
                table: table.to_owned(),
                or_value: false,
            };
        }
        if SchemaMark::TimeOfDay.is_on(shape) {
            return Place::Time;
        }
        match schema::kind(root, shape) {
            SchemaKind::Enum(words) => Place::Said(words),
            SchemaKind::Boolean => Place::YesOrNo,
            SchemaKind::Array(items) => self.of_shape(items),
            SchemaKind::Choice(among) => {
                let table = among.iter().find_map(|one| schema::table_of(one));
                table.map_or(Place::Free, |table| Place::Thing {
                    table: table.to_owned(),
                    or_value: self.words.may_be_worked_out(shape),
                })
            }
            _ => Place::Free,
        }
    }

    /// What can stand after `value`, the part before the caret of a value that comes to what is
    /// `taken`.
    fn within(&self, value: &str, taken: Option<ComesTo>) -> Place {
        let pieces = pieces(value);
        let Some((last, at)) = pieces.last() else {
            return Place::Value(taken);
        };
        let joined = pieces.iter().rposition(|(piece, _)| *piece == Piece::Joins);
        let begins = joined.map_or(0, |joined| pieces[joined].1.end);
        let yes_or_no = Some(ComesTo::one_of([ValueType::Boolean]));
        let taken = if joined.is_some() { yes_or_no } else { taken };
        match last {
            Piece::Joins => Place::Value(taken),
            Piece::Is => {
                let subject = &value[begins..at.start];
                self.said_of(subject).unwrap_or(Place::Free)
            }
            Piece::Compares => Place::Value(Some(ComesTo::one_of([ValueType::Number]))),
            Piece::Equals => match self.comes(&value[begins..at.start]) {
                Comes::Anything => Place::Value(None),
                Comes::To(types) => {
                    let beside = |ty: ValueType| match ty {
                        ValueType::Integer => ValueType::Number,
                        ty => ty,
                    };
                    let types: Vec<ValueType> = types.into_iter().map(beside).collect();
                    Place::Value(Some(ComesTo::one_of(types)))
                }
            },
            Piece::Counts => {
                let is_tested = |(piece, _): &(Piece, Range<usize>)| {
                    matches!(piece, Piece::Compares | Piece::Equals)
                };
                let whole = taken
                    .filter(|taken| taken.types == [ValueType::Integer])
                    .filter(|_| !pieces.iter().any(is_tested));
                let number = || ComesTo::one_of([ValueType::Number]);
                Place::Value(Some(whole.unwrap_or_else(number)))
            }
            Piece::Value => Place::Sign {
                left: self.comes(&value[begins..]),
                takes: taken,
            },
        }
    }

    /// What `value` comes to by itself.
    fn comes(&self, value: &str) -> Comes {
        let alone = Names {
            values: self.names.values.clone(),
            times: Vec::new(),
            takes: None,
            ..*self.names
        };
        read(value, &alone).map_or(Comes::Anything, |tree| self.names.comes(&tree))
    }

    /// The words `subject` can say it is.
    fn said_of(&self, subject: &str) -> Option<Place> {
        let word = match subject.trim_end().strip_suffix(')') {
            Some(_) => {
                let within = Around::of(subject.trim_end().strip_suffix(')')?);
                within.brackets.last()?.word
            }
            None => last_word(subject),
        };
        if let Some(value) = self.names.value(word) {
            let ValueIs::Said(said) = &value.is else {
                return None;
            };
            return Some(Place::Said(said.iter().map(|said| spaced(said)).collect()));
        }
        self.answers(self.words.shape(word)?).map(Place::Said)
    }

    /// What `shape` can be said to be, where it is such a word.
    fn answers(&self, shape: &Shape) -> Option<Vec<String>> {
        let WordForm::CallIs { is, .. } = shape.form else {
            return None;
        };
        let said = self.words.said(shape.word, is);
        Some(said.iter().map(|held| shape.said_as(held)).collect())
    }

    /// Everything that can stand at `place`. A few things are only told apart by what is `begun`.
    fn at(&self, place: &Place, begun: &str) -> Vec<Offer> {
        match place {
            Place::Value(takes) => self.values(takes.as_ref()),
            Place::Thing { table, or_value } => {
                let values = self.names.values.iter().flatten();
                let values = values.filter(|value| *or_value && value.names_one_of(table));
                let values = values.map(|value| value_offer(value, table_kind(table)));
                let keys = (self.names.things)(table);
                // How a thing is typed hangs on every other of its kind, so only those that can
                // be offered are asked.
                let begins = |key: &&String| name_of(key).to_lowercase().starts_with(begun);
                let things = keys.iter().filter(begins).map(|key| {
                    let typed = thing_typed(self.names, table, key);
                    plain(typed, table_kind(table), "")
                });
                values.chain(things).collect()
            }
            Place::Said(words) => {
                let words = words.iter().map(|word| plain(word.clone(), None, ""));
                words.collect()
            }
            Place::Named(named) => {
                let named = named.iter().map(|(name, kind)| Offer {
                    types: format!("{name}: "),
                    ..plain(name.clone(), kind.clone(), "")
                });
                named.collect()
            }
            Place::Time => {
                let times = self.names.times.iter();
                let times = times.map(|time| plain(name_typed(time), time_kind(), ""));
                times.collect()
            }
            Place::YesOrNo => yes_or_no().into(),
            Place::Sign { left, takes } => signs(left, takes.as_ref()),
            Place::Free => Vec::new(),
        }
    }

    /// The times of day whose own name goes on with what is `begun`, each as the question whether it
    /// is that time, where a yes or a no can stand.
    fn times_of_day(&self, place: &Place, begun: &str) -> Vec<Offer> {
        let Place::Value(takes) = place else {
            return Vec::new();
        };
        let asks = takes
            .as_ref()
            .is_none_or(|takes| Comes::to(ValueType::Boolean).fits(&takes.types));
        let times = self.names.times.iter();
        times
            .filter(|time| asks && time.to_lowercase().starts_with(begun))
            .map(|time| {
                let means = "While it is that time of day";
                plain(during(time), kind_of(ValueType::Boolean), means)
            })
            .collect()
    }

    /// Everything that comes to what is `taken`. Where that is a yes or a no, what can be compared
    /// into one follows.
    fn values(&self, taken: Option<&ComesTo>) -> Vec<Offer> {
        let every = self.every_value();
        let Some(taken) = taken else {
            return every.into_iter().map(|value| value.offer).collect();
        };
        let tests = Comes::to(ValueType::Boolean).fits(&taken.types);
        let compared = [ValueType::Number, ValueType::Text];
        let fits = |value: &Valued| {
            let taken_input = value
                .named
                .is_some_and(|named| named.is_taken(taken.inputs));
            taken_input || value.comes.fits(&taken.types)
        };
        let (fitting, others): (Vec<Valued>, Vec<Valued>) = every.into_iter().partition(fits);
        let others = others
            .into_iter()
            .filter(|value| tests && value.comes.fits(&compared));
        let offered = fitting.into_iter().chain(others);
        offered.map(|value| value.offer).collect()
    }

    /// Every word and name that can begin a value where the line stands, with what it comes to.
    fn every_value(&self) -> Vec<Valued<'_>> {
        let names = self.names;
        let mut every: Vec<Valued> = Vec::new();
        for value in names.values.iter().flatten() {
            let (comes, offer) = match &value.is {
                ValueIs::Said(said) => {
                    let said: Vec<String> = said.iter().map(|said| spaced(said)).collect();
                    let mut offer = value_offer(value, kind_of(ValueType::Boolean));
                    offer.signature.then = format!(" {IS} {}", said.join(" | "));
                    offer.types = format!("{} {IS} ", value.name);
                    (Comes::to(ValueType::Boolean), offer)
                }
                ValueIs::Of(comes) => (comes.clone(), value_offer(value, comes_kind(comes))),
                ValueIs::Input(input) => {
                    let kind = match input.table.as_deref() {
                        Some(table) => table_kind(table),
                        None => kind_of(input.ty.value_type()),
                    };
                    (value.comes(), value_offer(value, kind))
                }
            };
            every.push(Valued {
                comes,
                offer,
                named: Some(value),
            });
        }
        for shape in self.words.all() {
            let is_named = names.value(shape.word).is_some();
            let hidden = is_named && matches!(shape.form, WordForm::Bare);
            if !hidden && names.keeps_out(shape.word).is_none() {
                self.words_of(shape, &mut every);
            }
        }
        let comes = Comes::to(ValueType::Boolean);
        every.extend(yes_or_no().map(|offer| Valued::of(comes.clone(), offer)));
        every
    }

    /// Adds what `shape` is typed as, each with what it comes to.
    fn words_of(&self, shape: &Shape, every: &mut Vec<Valued>) {
        let word = shape.word;
        let comes = match Vocabulary::get().gives(word) {
            Gives::Always(ty) => Comes::to(ty),
            Gives::Worked => Comes::To(vec![ValueType::Integer, ValueType::Number]),
            Gives::Held(types) => Comes::To(types.to_vec()),
            Gives::ByWord(_) => {
                let WordForm::OwnWordOfField { field } = shape.form else {
                    return;
                };
                for said in self.words.said(word, field) {
                    let types = self.names.own(word, &said);
                    if !types.is_empty() {
                        let comes = Comes::To(types);
                        let offer = plain(said, comes_kind(&comes), shape.means);
                        every.push(Valued::of(comes, offer));
                    }
                }
                return;
            }
            Gives::Asked | Gives::Wired => return,
        };
        let gives = comes_kind(&comes);
        let mut offer = |name: &str, takes: Vec<Parameter>, then: String, means: &str| {
            let needed = takes.iter().any(|taken| !taken.optional);
            let types = match (needed, then.is_empty()) {
                (true, _) => format!("{name}("),
                (false, true) => name.to_owned(),
                (false, false) => format!("{name} {IS} "),
            };
            let offer = Offer {
                signature: Signature {
                    name: name.to_owned(),
                    takes,
                    then,
                    gives: Some(gives.clone()),
                },
                means: means.to_owned(),
                types,
            };
            every.push(Valued::of(comes.clone(), offer));
        };
        match shape.form {
            WordForm::Bare => offer(word, Vec::new(), String::new(), shape.means),
            WordForm::Before { of, .. } => {
                let of = self.parameters(word, of, false);
                offer(word, of, String::new(), shape.means);
            }
            WordForm::WordOfField { field } => {
                for said in self.words.said(word, field) {
                    offer(&said, self.whom().into_iter().collect(), String::new(), "");
                }
            }
            WordForm::Call { takes, keyed } => {
                let taken = self.taken(word, takes, keyed);
                offer(word, taken, String::new(), shape.means);
            }
            WordForm::CallIs { takes, .. } => {
                let answers = self.answers(shape).unwrap_or_default().join(" | ");
                let taken = self.taken(word, takes, &[]);
                offer(word, taken, format!(" {IS} {answers}"), shape.means);
            }
            WordForm::CallOfOne { of, takes } => {
                for field in of {
                    let is_block = self.words.is_block(word, field);
                    let whom = self.whom().filter(|_| is_block);
                    let mut taken: Vec<Parameter> = whom.into_iter().collect();
                    taken.extend(self.parameters(word, field, false));
                    if !is_block {
                        let after = takes.iter();
                        taken.extend(after.flat_map(|after| self.parameters(word, after, true)));
                    }
                    offer(word, taken, String::new(), shape.means);
                }
            }
            WordForm::OwnWordOfField { .. }
            | WordForm::ValueName { .. }
            | WordForm::ValueIs { .. }
            | WordForm::About { .. }
            | WordForm::Sign { .. }
            | WordForm::Joined { .. } => {}
        }
    }

    /// What the brackets of `word` take, in order.
    fn taken(&self, word: &str, takes: &[&str], keyed: &[&str]) -> Vec<Parameter> {
        let whom = self.whom().filter(|_| asks_someone(word));
        let placed = (takes.iter())
            .flat_map(|field| self.parameters(word, field, !self.words.needed(word, field)));
        let named = keyed
            .iter()
            .flat_map(|field| self.parameters(word, field, true));
        whom.into_iter().chain(placed).chain(named).collect()
    }

    /// The one a word asks of, where its brackets say whom.
    fn whom(&self) -> Option<Parameter> {
        let (about, who, _) = self.words.about()?;
        let said = self.names.itself != Itself::Unsaid;
        said.then(|| Parameter {
            name: WHO.to_owned(),
            kinds: self.kinds(who, self.words.field(about, who)),
            optional: false,
        })
    }

    /// The field `field` of `word` as its brackets take it: each field of its own, where it holds
    /// some, the first of them by its place.
    fn parameters(&self, word: &str, field: &str, optional: bool) -> Vec<Parameter> {
        let held = self.words.field(word, field);
        if !self.words.is_block(word, field) {
            return vec![Parameter {
                name: field.to_owned(),
                kinds: self.kinds(field, held),
                optional,
            }];
        }
        let fields = schema::properties(schema::non_null(self.words.root, held));
        let fields = fields.into_iter().enumerate();
        fields
            .map(|(place, (name, shape))| Parameter {
                name: name.clone(),
                kinds: self.kinds(name, shape),
                optional: optional || place > 0,
            })
            .collect()
    }

    /// The kinds of value the field `field`, which `held` describes, takes.
    fn kinds(&self, field: &str, held: &Value) -> Vec<ValueKind> {
        let root = self.words.root;
        let shape = schema::non_null(root, held);
        match self.of_shape(held) {
            Place::Value(Some(takes)) if !takes.types.is_empty() => {
                takes.types.iter().map(|ty| kind_of(*ty)).collect()
            }
            Place::Value(_) => vec![word_kind("value")],
            Place::Thing { table, .. } => {
                let mut kinds = vec![table_kind(&table)];
                // What names a thing or a place of the area by its own name.
                if let SchemaKind::Choice(among) = schema::kind(root, shape)
                    && among
                        .iter()
                        .any(|one| matches!(schema::kind(root, one), SchemaKind::Text))
                    && !self.words.may_be_worked_out(shape)
                {
                    kinds.insert(0, word_kind(field));
                }
                kinds
            }
            Place::Said(words) => words.iter().map(|word| word_kind(word)).collect(),
            Place::Time => vec![time_kind()],
            Place::YesOrNo => vec![kind_of(ValueType::Boolean)],
            Place::Named(_) | Place::Sign { .. } | Place::Free => {
                vec![match schema::kind(root, shape) {
                    SchemaKind::Number => kind_of(ValueType::Number),
                    SchemaKind::Integer => kind_of(ValueType::Integer),
                    _ => kind_of(ValueType::Text),
                }]
            }
        }
    }

    /// What is typed after a value picked in the brackets of a word, so that the next one can be
    /// typed at once: nothing where `rest` goes on already.
    fn after(&self, around: &Around, rest: &str) -> String {
        let Some(within) = around.brackets.last() else {
            return String::new();
        };
        if rest.trim_start().starts_with([',', ')']) {
            return String::new();
        }
        let word = within.word;
        let is_stat = self.words.by_field(word, true).is_some();
        let form = self.words.shape(word).map(|shape| shape.form);
        let more = match form {
            _ if is_stat => false,
            Some(WordForm::Call { takes, .. } | WordForm::CallIs { takes, .. }) => {
                let says_whom = self.names.itself != Itself::Unsaid;
                let asks = usize::from(asks_someone(word) && says_whom);
                let after = (within.nth + 1).saturating_sub(asks);
                takes
                    .iter()
                    .skip(after)
                    .any(|field| self.words.needed(word, field))
            }
            _ => false,
        };
        match (more, form) {
            (true, _) => ", ".to_owned(),
            (false, Some(WordForm::CallIs { .. })) => format!(") {IS} "),
            (false, _) => ")".to_owned(),
        }
    }
}

/// A way to begin a value, with what the value comes to.
struct Valued<'a> {
    comes: Comes,
    offer: Offer,
    /// The value it reads by its name, where it is that.
    named: Option<&'a ValueHere>,
}

impl Valued<'_> {
    fn of(comes: Comes, offer: Offer) -> Self {
        Valued {
            comes,
            offer,
            named: None,
        }
    }
}

/// The signs that go on after a value that comes to `left`, towards what is `taken`.
fn signs(left: &Comes, taken: Option<&ComesTo>) -> Vec<Offer> {
    let takes = |ty: ValueType| taken.is_none_or(|taken| Comes::to(ty).fits(&taken.types));
    let whole = taken.is_some_and(|taken| taken.types == [ValueType::Integer]);
    let counts = left.fits(&[ValueType::Number]);
    let is_test = left.fits(&[ValueType::Boolean]);
    let tests = takes(ValueType::Boolean);
    let numbers = whole || takes(ValueType::Number);
    let fits = |sign: &str| match sign {
        "+" | "-" | "*" => counts && (numbers || tests),
        "/" => counts && !whole && (numbers || tests),
        "<" | "<=" | ">" | ">=" => counts && tests,
        "==" | "!=" => tests,
        _ => is_test && tests,
    };
    let of_signs = Words::get().all().iter().filter(|shape| {
        matches!(shape.form, WordForm::Sign { .. } | WordForm::Joined { .. }) && fits(shape.word)
    });
    of_signs
        .map(|shape| {
            let gives = match Vocabulary::get().gives(shape.word) {
                Gives::Always(ty) => ty,
                _ if whole => ValueType::Integer,
                _ => ValueType::Number,
            };
            Offer {
                types: format!("{} ", shape.word),
                ..plain(shape.word.to_owned(), kind_of(gives), shape.means)
            }
        })
        .collect()
}

fn yes_or_no() -> [Offer; 2] {
    [YES, NO].map(|word| plain(word.to_owned(), kind_of(ValueType::Boolean), ""))
}

/// What is typed as it is called.
fn plain(name: String, kind: impl Into<Option<ValueKind>>, means: &str) -> Offer {
    Offer {
        types: name.clone(),
        signature: Signature::plain(name, kind.into()),
        means: means.to_owned(),
    }
}

fn value_offer(value: &ValueHere, kind: ValueKind) -> Offer {
    let means = match value.is {
        ValueIs::Input(_) => "What was typed or filled in",
        ValueIs::Of(_) | ValueIs::Said(_) => value.means,
    };
    plain(value.name.clone(), kind, means)
}

/// The name a value goes by in brackets, and what stands after it, where one begins with a name.
fn split_key(value: &str) -> Option<(&str, &str)> {
    let value = value.trim_start();
    let ends = value.find(|c: char| !c.is_alphanumeric() && c != '_')?;
    let (key, rest) = value.split_at(ends);
    let rest = rest.trim_start();
    Some((key, rest.strip_prefix(':').unwrap_or(rest)))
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

fn comes_kind(comes: &Comes) -> ValueKind {
    match comes {
        Comes::To(types) if let [only] = types.as_slice() => kind_of(*only),
        // The wider of two holds the other.
        Comes::To(types) => {
            let widest = types
                .iter()
                .find(|ty| types.iter().all(|other| ty.accepts(*other)));
            widest.map_or_else(|| word_kind("value"), |ty| kind_of(*ty))
        }
        Comes::Anything => word_kind("value"),
    }
}

/// A type of value as signatures name it, in the ink that is its own.
pub fn kind_of(ty: ValueType) -> ValueKind {
    let ink = match ty {
        ValueType::Boolean => Color32::from_rgb(0x8A, 0x3B, 0x5C),
        ValueType::Integer => Color32::from_rgb(0x1D, 0x67, 0x7E),
        ValueType::Number => ink::AZURE,
        ValueType::Text => ink::OCHRE,
        ValueType::Actor => ink::TYRIAN,
        ValueType::Actors => Color32::from_rgb(0x8C, 0x35, 0x93),
        ValueType::GlobalPlayer => Color32::from_rgb(0x4A, 0x3C, 0x9C),
        ValueType::Point => ink::VERDIGRIS,
        ValueType::Area => Color32::from_rgb(0x5C, 0x67, 0x14),
        ValueType::Offer => Color32::from_rgb(0x7A, 0x4B, 0x2A),
    };
    ValueKind {
        name: ty.word().to_owned(),
        ink,
    }
}

fn time_kind() -> ValueKind {
    ValueKind {
        name: "time".to_owned(),
        ink: Color32::from_rgb(0x9A, 0x4A, 0x10),
    }
}

/// The kind of the things of `table`, each kind the words name in an ink of its own.
fn table_kind(table: &str) -> ValueKind {
    let at = Words::get().tables().iter().position(|one| one == table);
    // Turned by this share of the wheel each time, hues never come close to one before.
    let hue = (at.unwrap_or_default() as f32 * 0.618_034).fract();
    ValueKind {
        name: one_of_kind(table),
        ink: ui::egui::ecolor::HsvaGamma {
            h: hue,
            s: 0.75,
            v: 0.45,
            a: 1.0,
        }
        .into(),
    }
}

/// A word that stands for itself, or a name nothing lists.
fn word_kind(word: &str) -> ValueKind {
    ValueKind {
        name: word.to_owned(),
        ink: ink::INK2,
    }
}

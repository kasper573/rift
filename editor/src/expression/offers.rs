//! What can stand at the caret of a line: the words, names and signs that fit there, each as its
//! signature, and nothing of a kind the place doesn't take.

use std::ops::Range;

use engine::core::content::{SchemaMark, name_of};
use engine::core::script::{ComesTo, Gives, ValueType, Vocabulary};
use serde_json::Value;
use ui::egui::Color32;
use ui::ink;
use ui::signature::{Parameter, Signature, ValueKind};

use super::comes::Comes;
use super::read::WHO;
use super::words::{Form, IS, NO, SHAPES, Shape, Words, YES, asks_someone, said_as};
use super::write::{during, name_typed, thing_typed};
use super::{InputName, Names, read};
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
    /// A thing of a kind, or where it says so an input that names one.
    Thing {
        table: String,
        or_input: bool,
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
                }),
                ')' => {
                    brackets.pop();
                }
                ',' => {
                    if let Some(within) = brackets.last_mut() {
                        within.nth += 1;
                        within.begins = at + 1;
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
        self.parameter(within, value)
    }

    /// What a value in the brackets of a word fills: by its place among them, or by the name it goes
    /// by.
    fn parameter<'l>(&self, within: &Bracket, value: &'l str) -> (Place, &'l str) {
        let word = within.word;
        let whom = (Place::Value(self.words.comes_to("about", WHO)), value);
        if self.words.by_field(word, true).is_some() {
            return (if within.nth == 0 { whom.0 } else { Place::Free }, value);
        }
        let Some(shape) = self.words.shape(word) else {
            return (Place::Free, value);
        };
        let asks = asks_someone(word);
        let (takes, keyed): (&[&str], &[&str]) = match shape.form {
            Form::Call { takes, keyed } => (takes, keyed),
            Form::Is { takes, .. } => (takes, &[]),
            Form::Count { of, statuses } => {
                if within.nth == 0 {
                    // Those that are counted, or the one whose statuses are.
                    return (Place::Value(self.words.comes_to(word, of)), value);
                }
                return self.of_field(word, statuses, within.nth - 1, value);
            }
            _ => return (Place::Free, value),
        };
        if asks && within.nth == 0 {
            return whom;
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
                or_input: false,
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
                    or_input: self.words.may_be_worked_out(shape),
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
            kept: self.names.kept.clone(),
            inputs: self.names.inputs.clone(),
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
        let shape = self.words.shape(word)?;
        self.answers(shape).map(Place::Said)
    }

    /// What `shape` can be said to be, where it is such a word.
    fn answers(&self, shape: &Shape) -> Option<Vec<String>> {
        let Form::Is { is, .. } = shape.form else {
            return None;
        };
        let said = self.words.said(shape.word, is);
        Some(said.iter().map(|held| said_as(shape.word, held)).collect())
    }

    /// Everything that can stand at `place`. A few things are only told apart by what is `begun`.
    fn at(&self, place: &Place, begun: &str) -> Vec<Offer> {
        match place {
            Place::Value(takes) => self.values(takes.as_ref()),
            Place::Thing { table, or_input } => {
                let inputs = self.names.inputs.iter();
                let inputs = inputs.filter(|input| *or_input && input.names_one_of(table));
                let inputs = inputs.map(|input| input_offer(input, table_kind(table)));
                let keys = (self.names.things)(table);
                // How a thing is typed hangs on every other of its kind, so only those that can
                // be offered are asked.
                let begins = |key: &&String| name_of(key).to_lowercase().starts_with(begun);
                let things = keys.iter().filter(begins).map(|key| {
                    let typed = thing_typed(self.names, table, key);
                    plain(typed, table_kind(table), "")
                });
                inputs.chain(things).collect()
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
                .input
                .is_some_and(|input| input.is_taken(taken.inputs));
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
        for input in &names.inputs {
            let kind = match input.takes.table() {
                Some(table) => table_kind(table),
                None => kind_of(input.takes.ty().value_type()),
            };
            every.push(Valued {
                comes: input.comes(),
                offer: input_offer(input, kind),
                input: Some(input),
            });
        }
        for kept in names.kept.iter().flatten() {
            let offer = plain(kept.name.clone(), comes_kind(&kept.comes), "Kept above");
            every.push(Valued::of(kept.comes.clone(), offer));
        }
        for shape in SHAPES {
            let is_named = names.keeps(shape.word)
                || (names.inputs.iter()).any(|input| input.name == shape.word);
            let hidden = is_named && matches!(shape.form, Form::Bare);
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
            Gives::Them => self.names.them_comes(),
            Gives::Worked => Comes::To(vec![ValueType::Integer, ValueType::Number]),
            Gives::Held(types) => Comes::To(types.to_vec()),
            Gives::ByWord(_) => {
                let Form::Own { field } = shape.form else {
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
            Gives::Asked | Gives::Named => return,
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
            Form::Bare => offer(word, Vec::new(), String::new(), shape.means),
            Form::Not { of } => {
                let of = self.parameters(word, of, false);
                offer(word, of, String::new(), shape.means);
            }
            Form::Stat { field } => {
                for said in self.words.said(word, field) {
                    offer(&said, vec![self.whom()], String::new(), "");
                }
            }
            Form::Call { takes, keyed } => {
                let taken = self.taken(word, takes, keyed);
                offer(word, taken, String::new(), shape.means);
            }
            Form::Is { takes, .. } => {
                let answers = self.answers(shape).unwrap_or_default().join(" | ");
                let taken = self.taken(word, takes, &[]);
                offer(word, taken, format!(" {IS} {answers}"), shape.means);
            }
            Form::Count { of, statuses } => {
                let those = self.parameters(word, of, false);
                offer(word, those, String::new(), "How many there are");
                let mut carried = vec![self.whom()];
                carried.extend(self.parameters(word, statuses, false));
                offer(word, carried, String::new(), "How many statuses they carry");
            }
            Form::Own { .. }
            | Form::Named { .. }
            | Form::About { .. }
            | Form::Sign { .. }
            | Form::Joined { .. } => {}
        }
    }

    /// What the brackets of `word` take, in order.
    fn taken(&self, word: &str, takes: &[&str], keyed: &[&str]) -> Vec<Parameter> {
        let whom = asks_someone(word).then(|| self.whom());
        let placed = (takes.iter())
            .flat_map(|field| self.parameters(word, field, !self.words.needed(word, field)));
        let named = keyed
            .iter()
            .flat_map(|field| self.parameters(word, field, true));
        whom.into_iter().chain(placed).chain(named).collect()
    }

    fn whom(&self) -> Parameter {
        Parameter {
            name: WHO.to_owned(),
            kinds: self.kinds(WHO, self.words.field("about", WHO)),
            optional: false,
        }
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
            Some(Form::Call { takes, .. } | Form::Is { takes, .. }) => {
                let asks = usize::from(asks_someone(word));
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
            (false, Some(Form::Is { .. })) => format!(") {IS} "),
            (false, _) => ")".to_owned(),
        }
    }
}

/// A way to begin a value, with what the value comes to.
struct Valued<'a> {
    comes: Comes,
    offer: Offer,
    /// The input it reads, where it is one.
    input: Option<&'a InputName>,
}

impl Valued<'_> {
    fn of(comes: Comes, offer: Offer) -> Self {
        Valued {
            comes,
            offer,
            input: None,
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
    let of_signs = SHAPES.iter().filter(|shape| {
        matches!(shape.form, Form::Sign { .. } | Form::Joined { .. }) && fits(shape.word)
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

fn input_offer(input: &InputName, kind: ValueKind) -> Offer {
    plain(input.name.clone(), kind, "What was typed or filled in")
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

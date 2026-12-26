//! What a line reads as: the tree a file holds, or the stretch of the line that is wrong and why.
//! Every value on it is held to what stands around it, so one of the wrong kind is told where it
//! is typed.

use std::ops::Range;

use engine::core::content::name_of;
use engine::core::script::ComesTo;
use serde_json::{Map, Value};

use super::comes::{Comes, takes_said};
use super::parse::{Arg, At, Typed};
use super::words::{Form, INPUT, KEPT, NO, Words, YES, asks_someone, said_as};
use super::work::number_value;
use super::write::during;
use super::{Names, Wrong};
use crate::schema::{self, SchemaKind};

pub(super) struct Reading<'a> {
    pub names: &'a Names<'a>,
    pub words: &'static Words,
}

/// The field whose value a sign before a number alone stands before.
const MINUS_OF: &str = "b";
/// The name the one a word asks of goes by in its brackets.
pub(super) const WHO: &str = "who";

/// Why what is typed, which comes to `comes`, can't be where only what is `wanted` can.
fn unfit(wanted: &ComesTo, comes: &Comes) -> String {
    format!(
        "{} goes here, not {}",
        ui::words::capitalised(&takes_said(wanted)),
        comes.said()
    )
}

fn wrong(at: &Range<usize>, said: impl Into<String>) -> Wrong {
    Wrong {
        at: at.clone(),
        said: said.into(),
        nearest: None,
    }
}

impl Reading<'_> {
    /// The tree `typed` is, which comes to something that is `wanted`, where anything is asked of it.
    pub fn value(&self, typed: &At<Typed>, wanted: Option<&ComesTo>) -> Result<Value, Wrong> {
        let tree = self.tree(typed)?;
        let comes = self.names.comes(&tree);
        match wanted {
            Some(wanted) if !self.names.fits(&tree, &comes, wanted) => {
                Err(wrong(&typed.at, unfit(wanted, &comes)))
            }
            _ => Ok(tree),
        }
    }

    /// As [`Self::value`], for the field `field` of `word`.
    fn field_of(&self, word: &str, field: &str, typed: &At<Typed>) -> Result<Value, Wrong> {
        self.value(typed, self.words.comes_to(word, field).as_ref())
    }

    fn tree(&self, typed: &At<Typed>) -> Result<Value, Wrong> {
        match &typed.node {
            Typed::Number(number) => Ok(number_value(*number)),
            Typed::Text(text) => Ok(Value::String(text.clone())),
            Typed::Group(inner) => self.tree(inner),
            Typed::Minus(of) => match self.field_of("-", MINUS_OF, of)? {
                Value::Number(number) => Ok(number_value(-number.as_f64().unwrap_or_default())),
                other => Ok(self.signed("-", number_value(0.0), other)),
            },
            Typed::Not(of) => {
                let Some(Form::Not { of: field }) = self.words.shape("not").map(|not| not.form)
                else {
                    return Err(wrong(&typed.at, "not can't be said here"));
                };
                Ok(self.word("not", [(field, self.field_of("not", field, of)?)]))
            }
            Typed::Pair(sign, a, b) => match self.words.shape(sign).map(|shape| shape.form) {
                Some(Form::Joined { of, .. }) => {
                    let mut joined = Vec::new();
                    self.joined((sign, of), typed, &mut joined)?;
                    Ok(self.word(sign, [(of, Value::Array(joined))]))
                }
                Some(Form::Sign {
                    a: first,
                    b: second,
                    ..
                }) => {
                    let a = self.field_of(sign, first, a)?;
                    let beside = self.names.comes(&a);
                    let b_at = &b.at;
                    let b = self.field_of(sign, second, b)?;
                    let other = self.names.comes(&b);
                    if !beside.compares_with(&other) {
                        let said = format!(
                            "{} is never {}",
                            ui::words::capitalised(&beside.said()),
                            other.said()
                        );
                        return Err(wrong(b_at, said));
                    }
                    Ok(self.word(sign, [(first, a), (second, b)]))
                }
                _ => Err(wrong(&typed.at, format!("{sign} can't be said here"))),
            },
            Typed::Is(subject, said) => self.is(subject, said),
            Typed::Name(name) => self.bare(name, &typed.at),
            Typed::Call(name, args) => self.call(name, args, &typed.at, None),
        }
    }

    /// Everything one `and` or `or` joins: what is typed in a row without brackets is one list.
    fn joined(
        &self,
        (sign, of): (&str, &str),
        typed: &At<Typed>,
        into: &mut Vec<Value>,
    ) -> Result<(), Wrong> {
        match &typed.node {
            Typed::Pair(same, a, b) if *same == sign => {
                self.joined((sign, of), a, into)?;
                into.push(self.field_of(sign, of, b)?);
            }
            _ => into.push(self.field_of(sign, of, typed)?),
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
        known.extend(
            self.names
                .kept
                .iter()
                .flatten()
                .map(|kept| kept.name.clone()),
        );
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
        let named = |word: &str| {
            let held = self.words.named(word, name);
            held.ok_or_else(|| self.unknown(name, at))
        };
        // Whoever made a page named its values, not the words, so a name of theirs is read first.
        if self.names.inputs.iter().any(|input| input.name == name) {
            return named(INPUT);
        }
        if self.names.keeps(name) {
            return named(KEPT);
        }
        self.stands(name, at)?;
        let own = self.words.by_field(name, false);
        if let Some((shape, field)) = own
            && !self.names.own(shape.word, name).is_empty()
        {
            return Ok(self.word(shape.word, [(field, Value::String(name.to_owned()))]));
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
        if own.is_some() {
            return Err(wrong(at, format!("It has no {name} of its own")));
        }
        if self.words.by_field(name, true).is_some() {
            return Err(wrong(at, format!("Say whose: {name}(me)")));
        }
        match &self.names.kept {
            Some(_) => Err(self.unknown(name, at)),
            None => named(KEPT),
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
        self.stands(word, &name.at)?;
        if let Some((shape, field)) = self.words.by_field(word, true) {
            let [who] = args else {
                return Err(wrong(at, format!("Say whose alone: {word}(me)")));
            };
            let asked = self.word(shape.word, [(field, Value::String(word.to_owned()))]);
            return Ok(self.about(self.whom(&who.value)?, asked));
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
                        Ok(self.word(word, [(of, self.field_of(word, of, &one.value)?)]))
                    }
                    [who, rest @ ..] if !rest.is_empty() => {
                        let block = self.block(word, statuses, rest, at)?;
                        let asked = self.word(word, [(statuses, block)]);
                        Ok(self.about(self.whom(&who.value)?, asked))
                    }
                    _ => Err(wrong(at, "count(those), or count(me, a status)")),
                };
            }
            _ => return Err(wrong(&name.at, format!("{word} takes no brackets"))),
        };
        let (who, args) = match (asks_someone(word), args) {
            (false, args) => (None, args),
            (true, [who, rest @ ..]) if who.key.as_ref().is_none_or(|key| key.node == WHO) => {
                (Some(&who.value), rest)
            }
            (true, _) => return Err(wrong(at, format!("Say whose: {word}(me)"))),
        };
        let mut held = Map::new();
        held.insert(self.words.tag.clone(), Value::String(word.to_owned()));
        if let [only] = takes
            && self.words.is_block(word, only)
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
            Some(who) => Ok(self.about(self.whom(who)?, asked)),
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
        let is_named = |field: &str| {
            let mut keys = args.iter().filter_map(|arg| arg.key.as_ref());
            keys.any(|key| key.node == field)
        };
        let all = takes;
        let takes: Vec<&'static str> = (all.iter().copied())
            .filter(|field| !is_named(field))
            .collect();
        let placed: Vec<&Arg> = args.iter().filter(|arg| arg.key.is_none()).collect();
        let needed = takes
            .iter()
            .filter(|field| self.words.needed(word, field))
            .count();
        if placed.len() > takes.len() || placed.len() < needed {
            let takes = all.join(", ");
            return Err(wrong(at, format!("{word} takes {word}({takes})")));
        }
        let mut left_out = takes.len() - placed.len();
        let mut placed = placed.into_iter();
        for field in &takes {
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
            let mut fields = all.iter().chain(keyed);
            let Some(field) = fields.find(|field| **field == key.node) else {
                return Err(wrong(&key.at, format!("{word} takes no {}", key.node)));
            };
            let value = self.held(self.words.field(word, field), &arg.value)?;
            held.insert((*field).to_owned(), value);
        }
        Ok(())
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
        let wanted = schema::comes_to(root, shape);
        let shape = schema::non_null(root, shape);
        if std::ptr::eq(shape, self.words.whole) {
            return self.value(typed, wanted.as_ref());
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
            SchemaKind::Number | SchemaKind::Integer => match self.value(typed, None)? {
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
                    return self.value(typed, wanted.as_ref());
                }
                match (plain, table) {
                    (Some(plain), _) => Ok(Value::String(plain.to_owned())),
                    (None, Some(table)) => Err(wrong(&typed.at, format!("Name {}", one(table)))),
                    (None, None) => Err(wrong(&typed.at, "A name stands here")),
                }
            }
            _ => self.value(typed, wanted.as_ref()),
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

    /// Whom a word asks of.
    fn whom(&self, typed: &At<Typed>) -> Result<Value, Wrong> {
        let who = self.words.shape("about").map(|about| about.form);
        match who {
            Some(Form::About { who, .. }) => self.field_of("about", who, typed),
            _ => self.value(typed, None),
        }
    }

    /// Whether the word typed as `name` is one that can be read where the line stands.
    fn stands(&self, name: &str, at: &Range<usize>) -> Result<(), Wrong> {
        let by_field = |stat| self.words.by_field(name, stat).map(|(shape, _)| shape.word);
        let shape = self.words.shape(name).map(|shape| shape.word);
        let Some(word) = shape.or_else(|| by_field(true)).or_else(|| by_field(false)) else {
            return Ok(());
        };
        match self.names.keeps_out(word) {
            Some(why) => Err(wrong(at, why)),
            None => Ok(()),
        }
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
            _ => {
                self.stands(name, &subject.at)?;
                Ok(self.word(name, [is]))
            }
        }
    }
}

pub(super) fn one(table: &str) -> String {
    let one = crate::lists::one_of_kind(table);
    format!("{} {one}", ui::words::article(&one))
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

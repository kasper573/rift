//! Every word of an expression: how each is typed, and what the engine says it holds.

use std::collections::HashMap;
use std::sync::LazyLock;

use engine::core::script::{ComesTo, Formula, Vocabulary};
use serde_json::{Map, Value};

use crate::schema::{self, SchemaKind};

/// How a word is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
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

pub(super) struct Shape {
    pub(super) word: &'static str,
    pub(super) form: Form,
    pub(super) means: &'static str,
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

pub(super) const LOOSEST: u8 = 0;
const OR: u8 = 1;
const AND: u8 = 2;
pub(super) const NOT: u8 = 3;
const COMPARED: u8 = 4;
const SUMMED: u8 = 5;
const MULTIPLIED: u8 = 6;

/// Every word of a formula, by how it is typed and what it gives.
pub(super) const SHAPES: &[Shape] = &[
    bare(ME, "Whoever does it"),
    bare(THEM, "Whoever it is about"),
    bare(EACH, "The one being moved"),
    bare("my_target", "Whom it is fighting"),
    bare("aim", "The spot the skill is aimed at"),
    bare("area", "The skill's area as it is laid"),
    bare("there", "The middle of the ground they live on"),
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
        word: KEPT,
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
        "everyone",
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
        "How long until they can do a quest again",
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

pub(super) const ME: &str = "me";
pub(super) const THEM: &str = "them";
pub(super) const EACH: &str = "each";
pub(super) const INPUT: &str = "input";
pub(super) const KEPT: &str = "kept";
pub(super) const IS: &str = "is";
pub(super) const YES: &str = "yes";
pub(super) const NO: &str = "no";

/// The words by name, each with the shape a file holds it in.
pub(super) struct Words {
    pub(super) root: &'static Value,
    /// The shape of a formula itself, which a word that holds another refers to.
    pub(super) whole: &'static Value,
    /// The field every word says its name in.
    pub(super) tag: String,
    known: HashMap<&'static str, (&'static Shape, &'static Value)>,
    tables: Vec<String>,
}

impl Words {
    pub(super) fn get() -> &'static Words {
        static WORDS: LazyLock<Words> = LazyLock::new(|| {
            let root = schema::of_type::<Formula>();
            let held = schema::tagged_variants(root, root);
            let tag = held
                .first()
                .map(|variant| variant.field.clone())
                .unwrap_or_default();
            let known: HashMap<_, _> = SHAPES
                .iter()
                .filter_map(|shape| {
                    let variant = held.iter().find(|variant| variant.tag == shape.word)?;
                    Some((shape.word, (shape, variant.schema)))
                })
                .collect();
            let mut tables = Vec::new();
            for shape in SHAPES {
                if let Some((_, held)) = known.get(shape.word) {
                    named_in(root, held, &mut tables);
                }
            }
            Words {
                root,
                whole: schema::resolve(root, root),
                tag,
                known,
                tables,
            }
        });
        &WORDS
    }

    pub(super) fn shape(&self, word: &str) -> Option<&'static Shape> {
        self.known.get(word).map(|(shape, _)| *shape)
    }

    pub(super) fn field(&self, word: &str, field: &str) -> &'static Value {
        self.known
            .get(word)
            .map_or(&Value::Null, |(_, held)| schema::property(held, field))
    }

    /// The tree of `word`, one typed by the name it holds, holding `name`.
    pub(super) fn named(&self, word: &str, name: &str) -> Option<Value> {
        let Form::Named { field } = self.shape(word)?.form else {
            return None;
        };
        let mut held = Map::new();
        held.insert(self.tag.clone(), Value::from(word));
        held.insert(field.to_owned(), Value::from(name));
        Some(Value::Object(held))
    }

    pub(super) fn needed(&self, word: &str, field: &str) -> bool {
        self.known
            .get(word)
            .is_some_and(|(_, held)| schema::required(held).contains(&field))
    }

    /// Whether the field `field` of `word` holds fields of its own.
    pub(super) fn is_block(&self, word: &str, field: &str) -> bool {
        let held = schema::non_null(self.root, self.field(word, field));
        matches!(schema::kind(self.root, held), SchemaKind::Object)
            && !std::ptr::eq(held, self.whole)
    }

    /// The kinds of thing the words name, each once.
    pub(super) fn tables(&self) -> &[String] {
        &self.tables
    }

    /// Whether a value of the shape `shape` may be a formula beside what else it may be.
    pub(super) fn may_be_worked_out(&self, shape: &Value) -> bool {
        let mut among = schema::alternatives(shape).iter();
        among.any(|one| std::ptr::eq(schema::resolve(self.root, one), self.whole))
    }

    /// What the formula in the field `field` of `word` comes to: anything, where it doesn't say.
    pub(super) fn comes_to(&self, word: &str, field: &str) -> Option<ComesTo> {
        schema::comes_to(self.root, self.field(word, field))
    }

    /// The words a field of a word is one of.
    pub(super) fn said(&self, word: &str, field: &str) -> Vec<String> {
        match schema::kind(self.root, self.field(word, field)) {
            SchemaKind::Enum(said) => said,
            _ => Vec::new(),
        }
    }

    /// The shape typed by a word of one of its fields: a stat, or a number of the thing's own.
    pub(super) fn by_field(
        &self,
        typed: &str,
        stat: bool,
    ) -> Option<(&'static Shape, &'static str)> {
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

    pub(super) fn every_typed(&self) -> Vec<String> {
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

/// Adds the kinds of thing the fields of `held` name, those of the fields they hold among them.
fn named_in(root: &Value, held: &Value, into: &mut Vec<String>) {
    for (_, field) in schema::properties(held) {
        let shape = schema::non_null(root, field);
        let among = std::iter::once(shape).chain(schema::alternatives(shape));
        let tables = among.filter_map(|one| schema::table_of(schema::resolve(root, one)));
        for table in tables {
            if !into.iter().any(|known| known == table) {
                into.push(table.to_owned());
            }
        }
        if matches!(schema::kind(root, shape), SchemaKind::Object) {
            named_in(root, shape, into);
        }
    }
}

/// The words a line knows how to type, by the name files hold each under.
pub fn words_typed() -> impl Iterator<Item = &'static str> {
    SHAPES.iter().map(|shape| shape.word)
}

/// How a word of an `is` is said on a line.
pub(super) fn said_as(word: &str, held: &str) -> String {
    SAID_AS
        .iter()
        .find(|(of, written, _)| *of == word && *written == held)
        .map_or_else(|| held.replace('_', " "), |(_, _, said)| (*said).to_owned())
}

pub(super) fn asks_someone(word: &str) -> bool {
    Vocabulary::get().asks_someone(word)
}

//! What a trigger, a step, a lasting row and a word say of themselves where each is registered, for
//! an editor to list and to show them by.

use super::RunnerKind;

/// How something a script is made of is called, what it does, and how it reads.
#[derive(Clone, Copy, Debug)]
pub struct Says {
    pub name: &'static str,
    /// What it does, or when it happens.
    pub means: &'static str,
    /// Its typed form, as a sentence: `{field}` a value, `{field:m}` one with its unit,
    /// `{field|words}` one with what stands there while it is not set (`@` the thing itself), `<…>`
    /// words that stand only while every value in them is set, `<?field …>` while a yes/no is yes,
    /// `<~field,field …>` while none of the fields is set, `*…*` what is said strongly, and after
    /// `;;` what stands apart at its end.
    pub reads: &'static str,
    /// How it reads on the kinds of owner that read it in words of their own.
    pub on: &'static [(RunnerKind, &'static str)],
    /// The words its fields hold that are said in other words, each with its field.
    pub words: &'static [(&'static str, &'static str, &'static str)],
    /// How what its fields hold reads, where that has fields of its own, as each of a list or a
    /// group does: by the field that holds it, which is none for what is itself a list.
    pub parts: &'static [(&'static str, &'static str)],
    pub counted: Option<Counted>,
}

/// What comes down to one number.
#[derive(Clone, Copy, Debug)]
pub struct Counted {
    /// The field that is the number.
    pub field: &'static str,
    /// How it reads without it: those that read alike are told apart by no more.
    pub reads: &'static str,
}

impl Says {
    pub const fn new(name: &'static str, means: &'static str, reads: &'static str) -> Says {
        Says {
            name,
            means,
            reads,
            on: &[],
            words: &[],
            parts: &[],
            counted: None,
        }
    }

    pub const fn on(mut self, on: &'static [(RunnerKind, &'static str)]) -> Says {
        self.on = on;
        self
    }

    pub const fn words(
        mut self,
        words: &'static [(&'static str, &'static str, &'static str)],
    ) -> Says {
        self.words = words;
        self
    }

    pub const fn parts(mut self, parts: &'static [(&'static str, &'static str)]) -> Says {
        self.parts = parts;
        self
    }

    pub const fn counted(mut self, field: &'static str, reads: &'static str) -> Says {
        self.counted = Some(Counted { field, reads });
        self
    }

    /// How it reads on an `owner`, where that is known.
    pub fn reads_on(&self, owner: Option<RunnerKind>) -> &'static str {
        let mut on = self.on.iter();
        on.find(|(kind, _)| Some(*kind) == owner)
            .map_or(self.reads, |(_, reads)| reads)
    }
}

/// What steps are about, by which a list of them groups them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::VariantArray)]
pub enum StepGroup {
    Talk,
    Order,
    Body,
    Fight,
    Show,
    Goods,
    Quests,
    Open,
    World,
}

impl StepGroup {
    pub fn title(self) -> &'static str {
        match self {
            StepGroup::Talk => "Talk",
            StepGroup::Order => "Order",
            StepGroup::Body => "Body",
            StepGroup::Fight => "Fight",
            StepGroup::Show => "Show",
            StepGroup::Goods => "Goods",
            StepGroup::Quests => "Quests and memory",
            StepGroup::Open => "Open",
            StepGroup::World => "World",
        }
    }
}

/// How a word is typed in a formula. The names are those of the fields it holds its parts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordForm {
    /// By its name alone.
    Bare,
    /// By its name and what it takes in brackets, the one it asks of first where it asks of
    /// someone; what is `keyed` goes by its name inside them: `from user`.
    Call {
        takes: &'static [&'static str],
        keyed: &'static [&'static str],
    },
    /// As a call, then `is` and a word of the field, `said` being how those are typed that are not
    /// typed as a file holds them.
    CallIs {
        takes: &'static [&'static str],
        is: &'static str,
        said: &'static [(&'static str, &'static str)],
    },
    /// Between its two values, the tighter the more it `binds`.
    Sign {
        binds: u8,
        a: &'static str,
        b: &'static str,
    },
    /// Between each two of its list.
    Joined { binds: u8, of: &'static str },
    /// Before what it turns round.
    Before { binds: u8, of: &'static str },
    /// By a word of the field, and whom it asks of in brackets.
    WordOfField { field: &'static str },
    /// By a word of the field alone.
    OwnWordOfField { field: &'static str },
    /// By the name the node reads a value by.
    ValueName { value: &'static str },
    /// By the name the node reads a value by, `is`, and a word the value can be said to be.
    ValueIs {
        value: &'static str,
        is: &'static str,
    },
    /// As a call of the first of the fields that is set, with the rest after it.
    CallOfOne {
        of: &'static [&'static str],
        takes: &'static [&'static str],
    },
    /// Never typed: the brackets of the word it holds say whom.
    About {
        who: &'static str,
        value: &'static str,
    },
}

impl WordForm {
    pub const fn call(takes: &'static [&'static str]) -> WordForm {
        WordForm::Call { takes, keyed: &[] }
    }

    pub const fn keyed(takes: &'static [&'static str], keyed: &'static [&'static str]) -> WordForm {
        WordForm::Call { takes, keyed }
    }

    pub const fn sign(binds: u8) -> WordForm {
        WordForm::Sign {
            binds,
            a: "a",
            b: "b",
        }
    }
}

/// How tightly the signs of formulas bind, the loosest first.
pub mod binds {
    pub const OR: u8 = 1;
    pub const AND: u8 = 2;
    pub const NOT: u8 = 3;
    pub const COMPARED: u8 = 4;
    pub const SUMMED: u8 = 5;
    pub const MULTIPLIED: u8 = 6;
}

/// How a word of formulas is typed, and what it gives in words.
#[derive(Clone, Copy, Debug)]
pub struct WordSays {
    pub form: WordForm,
    pub means: &'static str,
}

impl WordSays {
    pub const fn new(form: WordForm, means: &'static str) -> WordSays {
        WordSays { form, means }
    }
}

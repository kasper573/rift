//! What a thing asks of stats.

use super::StatKind;
use super::query::Stat;
use crate::core::script::formula::asking_words;
use crate::core::script::{Expr, Vocabulary, WordForm, WordSays};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.word::<StatWord>(
        "stat",
        WordSays::new(WordForm::WordOfField { field: "stat" }, "A stat of someone"),
    );
}

asking_words! {
    StatWord { stat: StatKind } gives Number => |word, _cx, of| Expr::query(Stat { of, stat: word.stat });
}

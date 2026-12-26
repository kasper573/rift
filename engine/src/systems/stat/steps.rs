//! What a thing asks of stats.

use super::StatKind;
use super::query::Stat;
use crate::core::script::formula::asking_words;
use crate::core::script::{Expr, Vocabulary};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.word::<StatWord>("stat");
}

asking_words! {
    StatWord { stat: StatKind } gives Number => |word, _cx, of| Expr::query(Stat { of, stat: word.stat });
}

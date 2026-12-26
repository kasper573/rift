//! What a thing asks of parties.

use super::query::InParty;
use crate::core::script::formula::asking_words;
use crate::core::script::{Expr, Vocabulary, WordForm, WordSays};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.word::<InPartyWord>(
        "in_party",
        WordSays::new(WordForm::call(&[]), "Whether someone is in a party"),
    );
}

asking_words! {
    InPartyWord {} gives Boolean => |_word, _cx, of| Expr::query(InParty { of });
}

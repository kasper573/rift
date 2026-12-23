//! Character names: what a name may be, what claims it, and the words a game refuses in one. A
//! name is read as the eye reads it: letters that only look like others, accents, stacked marks,
//! invisible characters and the tricks of right-to-left text are seen through before it is matched
//! or claimed, so a disguised word is still the word and a look-alike name is still the name.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use unicode_security::MixedScript;
use unicode_segmentation::UnicodeSegmentation;

use super::test_character::TestCharacterDef;
use crate::core::content::{Content, ContentFile, ContentId, RowCheck, SchemaMark};
use crate::systems::npc::NpcDef;

pub type WordListId = ContentId<WordListDef>;

/// Words a game refuses in a name, written plainly: the screening sees through how they are
/// disguised, so "word" alone stands for "w0rd", "w-o-r-d" and "ẉọṛḍ".
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordListDef {
    /// The words in the list.
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub words: Vec<String>,
}

impl ContentFile for WordListDef {
    const TABLE: &'static str = "word_list";

    fn check(&self, cx: &mut RowCheck) {
        for (index, word) in self.words.iter().enumerate() {
            if word.trim().is_empty() || word.trim() != word {
                cx.error(
                    format!("/words/{index}"),
                    "not a word",
                    format!("{word:?}"),
                    "a word with no space before or after it",
                );
            }
        }
    }
}

/// What a game asks of a character's name.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CharacterNameRules {
    /// The fewest letters a name has, counted as a reader counts them.
    pub min: u32,
    /// The most letters a name has.
    pub max: u32,
    /// The words no name may hold, anywhere in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("none"))]
    pub banned: Option<WordListId>,
}

impl CharacterNameRules {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/min"), self.min, 1, "letters");
        cx.at_least(format!("{pointer}/max"), self.max, self.min, "letters");
    }
}

/// A name as it is read when it is matched and claimed: the same for every name a reader would
/// take for it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CuredName(String);

impl CuredName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a name can't be had, the first rule it breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum CharacterNameRefusal {
    TooShort {
        min: u32,
    },
    TooLong {
        max: u32,
    },
    /// Not letters of one script, a word the game refuses, or a name the game's own characters
    /// have. Which of them is never said, so a list can't be probed word by word.
    NotAllowed,
}

/// The name a player typed as it is kept: without the space around it.
pub fn trimmed(name: &str) -> &str {
    name.trim()
}

/// Whether `typed` is `name` typed again, as a reader would take it.
pub fn typed_again(typed: &str, name: &str) -> bool {
    let cure = |text: &str| {
        decancer::cure(trimmed(text), decancer::Options::default())
            .ok()
            .map(String::from)
    };
    cure(typed).is_some_and(|typed| cure(name) == Some(typed))
}

/// Screens `name` against the game's rules: its length, its letters, the game's words and the
/// names of the game's own characters. What claims it once it passes.
pub fn screen(
    content: &Content,
    rules: &CharacterNameRules,
    name: &str,
) -> Result<CuredName, CharacterNameRefusal> {
    let name = trimmed(name);
    if name
        .chars()
        .nth(rules.max as usize * MOST_CHARS_PER_LETTER)
        .is_some()
    {
        return Err(CharacterNameRefusal::TooLong { max: rules.max });
    }
    let letters = name.graphemes(true).count() as u32;
    if letters < rules.min {
        return Err(CharacterNameRefusal::TooShort { min: rules.min });
    }
    if letters > rules.max {
        return Err(CharacterNameRefusal::TooLong { max: rules.max });
    }
    if !lettered(name) || !name.is_single_script() {
        return Err(CharacterNameRefusal::NotAllowed);
    }
    let cured = decancer::cure(name, decancer::Options::default())
        .map_err(|_| CharacterNameRefusal::NotAllowed)?;
    if let Some(banned) = rules.banned
        && !cured.find_multiple(&banned.get(content).words).is_empty()
    {
        return Err(CharacterNameRefusal::NotAllowed);
    }
    if reserved(content).any(|taken| cured == taken) {
        return Err(CharacterNameRefusal::NotAllowed);
    }
    Ok(CuredName(cured.into()))
}

/// Letters, with at most one space, apostrophe or hyphen between two of them.
fn lettered(name: &str) -> bool {
    let mut after_letter = false;
    for c in name.chars() {
        if c.is_alphabetic() {
            after_letter = true;
        } else if SEPARATORS.contains(&c) && after_letter {
            after_letter = false;
        } else {
            return false;
        }
    }
    after_letter
}

/// The names the game's own characters have, which no player's may take.
fn reserved(content: &Content) -> impl Iterator<Item = &str> {
    let npcs = content
        .ids::<NpcDef>()
        .map(|npc| npc.get(content).name.as_str());
    let tests = content
        .ids::<TestCharacterDef>()
        .map(|character| character.get(content).name.as_str());
    npcs.chain(tests)
}

const SEPARATORS: [char; 4] = [' ', '\'', '\u{2019}', '-'];

/// The most characters one letter of a name is written with: a base and the marks over or under
/// it. A name of more is refused before it is read at all, as a client can send one of any size.
const MOST_CHARS_PER_LETTER: usize = 4;

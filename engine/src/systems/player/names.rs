//! Character names: what a name may be, what claims it, and the words a game refuses in one. A
//! name is read as the eye reads it: letters that only look like others, accents, stacked marks,
//! invisible characters and the tricks of right-to-left text are seen through before it is matched
//! or claimed, so a disguised word is still the word and a look-alike name is still the name.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use unicode_security::MixedScript;
use unicode_segmentation::UnicodeSegmentation;

use super::test_character::TestCharacterDef;
use crate::core::content::{Content, RowCheck, SchemaMark};
use crate::systems::command::input::SEPARATOR;
use crate::systems::npc::NpcDef;

/// What a game asks of a character's name.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CharacterNameRules {
    /// The fewest letters a name has, counted as a reader counts them.
    #[schemars(title = "Fewest letters")]
    pub min: u32,
    /// The most letters a name has.
    #[schemars(title = "Most letters")]
    pub max: u32,
    /// The words no name may hold, written plainly: they are found however they are disguised.
    ///
    /// "word" alone stands for "w0rd", "w-o-r-d" and "ẉọṛḍ".
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    #[schemars(title = "Banned words")]
    pub banned: Vec<String>,
}

impl CharacterNameRules {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/min"), self.min, 1, "letters");
        cx.at_least(format!("{pointer}/max"), self.max, self.min, "letters");
        for (index, word) in self.banned.iter().enumerate() {
            if word.trim().is_empty() || word.trim() != word {
                cx.error(
                    format!("{pointer}/banned/{index}"),
                    "not a word",
                    format!("{word:?}"),
                    "a word with no space before or after it",
                );
            }
        }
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

/// Whether a command line can name a player called `name`, which it types as one of its parts.
pub fn typeable(name: &str) -> bool {
    !name.is_empty() && trimmed(name) == name && !name.contains(SEPARATOR)
}

/// A name for a character made after something called `called`, whose own name is under no rule of
/// a character's: its words without what parts them on a command line, as many as there is room for.
pub fn named_after(rules: &CharacterNameRules, called: &str) -> String {
    let parts = called.split(SEPARATOR).map(trimmed);
    let words: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    fitted(rules, &words.join(" ")).to_owned()
}

/// As much of `name` as `rules` leave a name room for.
pub fn fitted<'n>(rules: &CharacterNameRules, name: &'n str) -> &'n str {
    let past = name.grapheme_indices(true).nth(rules.max as usize);
    past.map_or(name, |(end, _)| name[..end].trim_end())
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
    if !cured.find_multiple(&rules.banned).is_empty() {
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

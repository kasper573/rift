use std::cell::RefCell;
use std::ops::Range;

use egui::TextBuffer;
use egui::text::CharIndex;

/// What stands in the plain text for a mark.
pub(super) const MARK: char = '\u{FFFC}';

#[derive(Clone, Debug, PartialEq)]
pub struct StyledCell<S, M> {
    pub is: StyledCellIs<M>,
    pub worn: Vec<S>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StyledCellIs<M> {
    Letter(char),
    /// One thing among the letters, which is passed and taken away whole.
    Mark(M),
}

/// A text by its letters and marks, each with the styles it wears.
#[derive(Clone, Debug, PartialEq)]
pub struct StyledWords<S, M>(pub Vec<StyledCell<S, M>>);

impl<S, M> Default for StyledWords<S, M> {
    fn default() -> Self {
        StyledWords(Vec::new())
    }
}

impl<S: Clone, M> StyledWords<S, M> {
    pub fn push_words(&mut self, text: &str, worn: &[S]) {
        self.0.extend(text.chars().map(|letter| StyledCell {
            is: StyledCellIs::Letter(letter),
            worn: worn.to_vec(),
        }));
    }

    pub fn push_mark(&mut self, mark: M, worn: &[S]) {
        self.0.push(StyledCell {
            is: StyledCellIs::Mark(mark),
            worn: worn.to_vec(),
        });
    }
}

impl<S, M> StyledWords<S, M> {
    /// The marks, each by its place among the letters and marks.
    pub fn marks(&self) -> impl Iterator<Item = (usize, &M)> {
        let cells = self.0.iter().enumerate();
        cells.filter_map(|(place, cell)| match &cell.is {
            StyledCellIs::Mark(mark) => Some((place, mark)),
            StyledCellIs::Letter(_) => None,
        })
    }

    /// The letters, with one that stands for nothing else where a mark is.
    pub(super) fn plain(&self) -> String {
        self.0.iter().map(StyledCell::plain).collect()
    }
}

impl<S, M> StyledCell<S, M> {
    fn plain(&self) -> char {
        match self.is {
            StyledCellIs::Letter(letter) => letter,
            StyledCellIs::Mark(_) => MARK,
        }
    }
}

/// A styled text as a text box types in it, each letter keeping what it wears.
pub(super) struct StyledBuffer<'a, S, M> {
    plain: String,
    words: &'a RefCell<StyledWords<S, M>>,
    /// What was copied last, which is put back in its styles where it is pasted.
    copied: Option<StyledWords<S, M>>,
}

impl<'a, S, M> StyledBuffer<'a, S, M> {
    pub fn new(
        words: &'a RefCell<StyledWords<S, M>>,
        copied: Option<StyledWords<S, M>>,
    ) -> StyledBuffer<'a, S, M> {
        StyledBuffer {
            plain: words.borrow().plain(),
            words,
            copied,
        }
    }
}

impl<S, M> TextBuffer for StyledBuffer<'_, S, M>
where
    S: Clone + PartialEq + 'static,
    M: Clone + PartialEq + 'static,
{
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        &self.plain
    }

    fn insert_text(&mut self, text: &str, at: CharIndex) -> usize {
        let mut words = self.words.borrow_mut();
        let at = at.0.min(words.0.len());
        let pasted = self.copied.as_ref().filter(|copied| {
            let several = copied.0.len() > 1 || text.contains(MARK);
            several && copied.plain() == text
        });
        let added: Vec<StyledCell<S, M>> = match pasted {
            Some(copied) => copied.0.clone(),
            None => {
                let mut added: Vec<StyledCell<S, M>> = Vec::new();
                for letter in text.chars() {
                    let before = added.last().or(at.checked_sub(1).map(|at| &words.0[at]));
                    let worn = worn_between(before, letter, words.0.get(at));
                    added.push(StyledCell {
                        is: StyledCellIs::Letter(letter),
                        worn,
                    });
                }
                added
            }
        };
        let count = added.len();
        words.0.splice(at..at, added);
        self.plain = words.plain();
        count
    }

    fn delete_char_range(&mut self, range: Range<CharIndex>) {
        let mut words = self.words.borrow_mut();
        let end = range.end.0.min(words.0.len());
        words.0.drain(range.start.0.min(end)..end);
        self.plain = words.plain();
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<StyledBuffer<'static, S, M>>()
    }
}

/// What `letter` wears typed between the two: what both do, and where it goes on with the word
/// before it, all that wears.
fn worn_between<S: Clone + PartialEq, M>(
    before: Option<&StyledCell<S, M>>,
    letter: char,
    after: Option<&StyledCell<S, M>>,
) -> Vec<S> {
    let Some(before) = before else {
        return Vec::new();
    };
    let goes_on = letter.is_alphanumeric()
        && matches!(before.is, StyledCellIs::Letter(last) if last.is_alphanumeric());
    if goes_on {
        return before.worn.clone();
    }
    let after = after.map_or(&[][..], |after| &after.worn);
    let both = before.worn.iter().filter(|worn| after.contains(worn));
    both.cloned().collect()
}

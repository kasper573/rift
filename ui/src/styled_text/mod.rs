//! Text edited as it will be read: words in their styles, and marks among them that stand for
//! something other than letters. Marking words brings up a menu of the styles they can wear.

mod field;
mod menu;
mod words;

use egui::TextFormat;

pub use field::{
    FieldKey, FieldKeyWhen, MarkOffer, MarkOffers, StyledField, StyledFieldShown, StyledMarkShown,
};
pub use words::{StyledCell, StyledCellIs, StyledWords};

/// The styles a text can wear and the marks that can stand in it.
pub trait TextStyles {
    type Style: Clone + PartialEq + Send + Sync + 'static;
    type Mark: Clone + PartialEq + Send + Sync + 'static;

    /// Every kind of style. Words wear one of a kind at a time.
    fn kinds(&self) -> &[StyleKind<Self::Style>];

    /// Whether all of the text wears what any of it does.
    fn wears_as_one(&self) -> bool {
        false
    }

    /// How words that wear `worn` are lettered, being `plain` without.
    fn lettered(&self, worn: &[Self::Style], plain: TextFormat) -> TextFormat;

    /// What `mark` says.
    fn mark_says(&self, mark: &Self::Mark) -> String;

    /// Whether `mark` wears styles as words do.
    fn mark_wears(&self, mark: &Self::Mark) -> bool;
}

#[derive(Clone, Debug)]
pub struct StyleKind<S> {
    pub title: &'static str,
    /// Its styles, each by its name.
    pub styles: Vec<(S, String)>,
}

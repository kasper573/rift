use std::fmt::Display;

use super::needed::NEEDED;
use super::report::ContentProblem;

#[derive(Default)]
pub struct RowCheck {
    errors: Vec<RowError>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowError {
    pub pointer: String,
    pub problem: ContentProblem,
}

impl RowCheck {
    /// Whether anything is told at `pointer` already.
    pub fn told(&self, pointer: &str) -> bool {
        self.errors.iter().any(|error| error.pointer == pointer)
    }

    pub fn error(
        &mut self,
        pointer: impl Into<String>,
        rule: &'static str,
        found: impl Display,
        expected: impl Display,
    ) {
        self.problem(pointer, ContentProblem::new(rule, found, expected));
    }

    /// A value still to be stated, that only what else the game holds tells is needed.
    pub fn gap(&mut self, pointer: impl Into<String>, found: impl Display, expected: impl Display) {
        self.problem(pointer, ContentProblem::new(NEEDED, found, expected).gap());
    }

    /// A list that is nothing without any of `what`, which are still to be given where it holds none.
    pub fn some(&mut self, pointer: impl Into<String>, held: usize, what: &str) {
        if held == 0 {
            self.gap(pointer, format!("no {what}"), what);
        }
    }

    /// More that is still to be put in what is there, which does as it is until then.
    pub fn short(
        &mut self,
        pointer: impl Into<String>,
        found: impl Display,
        expected: impl Display,
    ) {
        self.problem(
            pointer,
            ContentProblem::new(NEEDED, found, expected).short(),
        );
    }

    /// Something wrong the game loads with all the same.
    pub fn flaw(
        &mut self,
        pointer: impl Into<String>,
        rule: &'static str,
        found: impl Display,
        expected: impl Display,
    ) {
        self.problem(pointer, ContentProblem::new(rule, found, expected).flaw());
    }

    pub fn problem(&mut self, pointer: impl Into<String>, problem: ContentProblem) {
        self.errors.push(RowError {
            pointer: pointer.into(),
            problem,
        });
    }

    pub fn range<T: PartialOrd + Display + Copy>(
        &mut self,
        pointer: impl Into<String>,
        value: T,
        min: T,
        max: T,
        what: &str,
    ) {
        if value < min || value > max {
            self.error(
                pointer,
                "out of range",
                value,
                format!("{what} {min} to {max}"),
            );
        }
    }

    /// `value` more than `floor` and at most `max`.
    pub fn above_up_to<T: PartialOrd + Display + Copy>(
        &mut self,
        pointer: impl Into<String>,
        value: T,
        floor: T,
        max: T,
        what: &str,
    ) {
        if value <= floor || value > max {
            self.error(
                pointer,
                "out of range",
                value,
                format!("{what} more than {floor}, up to {max}"),
            );
        }
    }

    pub fn at_least<T: PartialOrd + Display + Copy>(
        &mut self,
        pointer: impl Into<String>,
        value: T,
        min: T,
        what: &str,
    ) {
        if value < min {
            self.error(
                pointer,
                "out of range",
                value,
                format!("at least {min} {what}"),
            );
        }
    }

    pub fn text(&mut self, pointer: impl Into<String>, text: &str, min: usize, max: usize) {
        let length = text.chars().count();
        let blank = min > 0 && text.trim().is_empty();
        if blank || length < min || length > max {
            let expected = match min {
                0 => format!("at most {max} characters"),
                _ => format!("{min} to {max} characters, not blank"),
            };
            self.error(pointer, "out of range", format!("{text:?}"), expected);
        }
    }

    pub fn count(
        &mut self,
        pointer: impl Into<String>,
        count: usize,
        min: usize,
        max: usize,
        what: &str,
    ) {
        if count < min || count > max {
            self.error(
                pointer,
                "out of range",
                format!("{count} {what}"),
                format!("{min} to {max} {what}"),
            );
        }
    }

    pub fn extend(&mut self, other: RowCheck) {
        self.errors.extend(other.errors);
    }

    pub fn into_errors(self) -> Vec<RowError> {
        self.errors
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }
}

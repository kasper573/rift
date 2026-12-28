use std::collections::BTreeMap;
use std::fmt::{self, Display};
use ui::words;

use crate::core::math::Pos;
use crate::core::units::Meters;

#[derive(Clone, Debug, PartialEq)]
pub struct LoadError {
    pub file: String,
    pub at: ErrorPlace,
    pub problem: ContentProblem,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentProblem {
    pub rule: &'static str,
    pub found: String,
    pub expected: String,
    pub nearest: Option<String>,
    /// A point of the ground where what is wrong would be fine, when the rule knows one.
    pub spot: Option<Pos<Meters>>,
    pub weight: Weight,
}

/// What a problem keeps from happening. A game is held to be without any of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Weight {
    /// The game doesn't load, and no edit may bring it.
    #[default]
    Refused,
    /// The game doesn't start for want of something that is still to be made, a value to be
    /// stated or a way for players to come to the thing, though it can be worked on.
    Gap,
    /// The game doesn't start for want of more of what is there already, which does as it is for
    /// whoever works on it.
    Short,
    /// The game loads with it: something wrong with the world the files make, which its designer
    /// mends there.
    Flaw,
}

impl ContentProblem {
    /// Whether what must be there is told as a sentence of its own, which says it all.
    fn expects_in_a_sentence(&self) -> bool {
        self.expected.ends_with('.')
    }
}

impl Weight {
    /// Whether the game waits only for its maker to give what it still lacks.
    pub fn is_lacking(self) -> bool {
        matches!(self, Weight::Gap | Weight::Short)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorPlace {
    WholeFile,
    Json {
        line: usize,
        column: usize,
        pointer: String,
    },
    Csv {
        row: usize,
        column: usize,
    },
    Text {
        line: usize,
        column: usize,
    },
}

pub const VERSION_RULE: &str = "content version";

/// The rule two things break that saves know by the same path.
pub const SAME_IDENTITY: &str = "identity";

/// The rule a file breaks that isn't JSON.
pub const INVALID_JSON: &str = "invalid json";

/// The rule a file breaks that is based on what nothing can be based on.
pub const BASED: &str = "based on";

/// The rule a path breaks when nothing is at it.
pub const MISSING_FILE: &str = "missing file";

/// The rule a file breaks that went while the game loaded.
const GONE: &str = "file gone";

#[derive(Clone)]
pub struct LoadReport {
    pub folder: String,
    pub build: String,
    pub version: String,
    pub outcome: String,
    pub errors: Vec<LoadError>,
}

impl LoadReport {
    pub fn new(
        folder: impl Into<String>,
        build: impl Into<String>,
        version: impl Into<String>,
        outcome: impl Into<String>,
        mut errors: Vec<LoadError>,
    ) -> LoadReport {
        errors.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
        LoadReport {
            folder: folder.into(),
            build: build.into(),
            version: version.into(),
            outcome: outcome.into(),
            errors,
        }
    }

    /// Whether files went as the game loaded, so what it says is of no state the game was ever in.
    pub fn is_of_files_gone(&self) -> bool {
        self.errors.iter().any(|error| error.problem.rule == GONE)
    }

    pub fn files(&self) -> usize {
        let mut files: Vec<&str> = self
            .errors
            .iter()
            .map(|error| error.file.as_str())
            .collect();
        files.sort_unstable();
        files.dedup();
        files.len()
    }
}

impl LoadError {
    /// `file`, which the folder was seen to hold, isn't there once it is read.
    pub(super) fn gone(file: &str) -> LoadError {
        LoadError {
            file: file.to_owned(),
            at: ErrorPlace::WholeFile,
            problem: ContentProblem::new(
                GONE,
                "taken away while the game loaded",
                "a file that stays there as the game loads",
            ),
        }
    }
}

impl Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.at.location(&self.file), self.problem)
    }
}

impl ContentProblem {
    pub fn new(rule: &'static str, found: impl Display, expected: impl Display) -> ContentProblem {
        ContentProblem {
            rule,
            found: found.to_string(),
            expected: expected.to_string(),
            nearest: None,
            spot: None,
            weight: Weight::Refused,
        }
    }

    /// The problem as one the game loads with.
    pub fn flaw(self) -> ContentProblem {
        ContentProblem {
            weight: Weight::Flaw,
            ..self
        }
    }

    /// The problem as one that keeps the game from loading, whoever loads it.
    pub fn refused(self) -> ContentProblem {
        ContentProblem {
            weight: Weight::Refused,
            ..self
        }
    }

    /// The problem as something still to be made.
    pub fn gap(self) -> ContentProblem {
        ContentProblem {
            weight: Weight::Gap,
            ..self
        }
    }

    /// The problem as something there that is still to be filled.
    pub fn short(self) -> ContentProblem {
        ContentProblem {
            weight: Weight::Short,
            ..self
        }
    }

    pub fn near(self, nearest: Option<String>) -> ContentProblem {
        ContentProblem { nearest, ..self }
    }

    pub fn at_spot(self, spot: Option<Pos<Meters>>) -> ContentProblem {
        ContentProblem { spot, ..self }
    }

    /// What it says besides the name of its rule.
    pub fn told(&self) -> String {
        let nearest = self.nearest.as_ref();
        let nearest = nearest.map_or_else(String::new, |nearest| format!(" (nearest {nearest})"));
        if self.expects_in_a_sentence() {
            return format!("{}{nearest}", self.expected);
        }
        format!(
            "{}, where there must be {}{nearest}",
            self.found, self.expected
        )
    }

    /// What it asks for, without what else would do: *an icon*, of a thing that lacks one.
    pub fn wanted(&self) -> &str {
        let wanted = self.expected.split_once(", ");
        wanted.map_or(&self.expected, |(wanted, _)| wanted)
    }

    pub fn unknown_row(table: &str, path: &str, nearest: Option<&str>) -> ContentProblem {
        ContentProblem::new(
            MISSING_FILE,
            format!("{path:?}"),
            format!("the path of {} {table} file", article(table)),
        )
        .near(nearest.map(|near| format!("{near:?}")))
    }
}

/// What is wrong, as everyone is told it: on a line of a page, among the problems and by a check
/// of the folder.
impl Display for ContentProblem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.expects_in_a_sentence() {
            return f.write_str(&self.told());
        }
        write!(f, "{}: {}", self.rule, self.told())
    }
}

impl ErrorPlace {
    pub fn location(&self, file: &str) -> String {
        match self {
            ErrorPlace::WholeFile => file.to_owned(),
            ErrorPlace::Json { line, column, .. }
            | ErrorPlace::Csv { row: line, column }
            | ErrorPlace::Text { line, column } => format!("{file}:{line}:{column}"),
        }
    }

    /// The JSON pointer to where the problem is, the whole document's when it has no finer place.
    pub fn pointer(&self) -> &str {
        match self {
            ErrorPlace::Json { pointer, .. } => pointer,
            _ => "",
        }
    }

    pub fn within(&self) -> String {
        match self {
            ErrorPlace::WholeFile => "whole file".to_owned(),
            ErrorPlace::Json { pointer, .. } => pointer.clone(),
            ErrorPlace::Csv { row, column } => format!("row {row}, column {column}"),
            ErrorPlace::Text { line, column } => format!("line {line}, column {column}"),
        }
    }
}

pub(super) type SortKey<'a> = (u8, &'a str, usize, usize, String, &'a str);

pub(super) fn sort_key(error: &LoadError) -> SortKey<'_> {
    let (line, column, within) = match &error.at {
        ErrorPlace::WholeFile => (0, 0, String::new()),
        ErrorPlace::Json {
            line,
            column,
            pointer,
        } => (*line, *column, pointer.clone()),
        ErrorPlace::Csv { row, column } | ErrorPlace::Text { line: row, column } => {
            (*row, *column, String::new())
        }
    };
    let rank = match (
        error.problem.rule == VERSION_RULE,
        error.file == super::SETTINGS_FILE,
    ) {
        (true, _) => 2,
        (false, true) => 0,
        (false, false) => 1,
    };
    (rank, &error.file, line, column, within, error.problem.rule)
}

impl Display for LoadReport {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f, "# Rift content load report")?;
        writeln!(f, "folder   {}", self.folder)?;
        writeln!(
            f,
            "engine   rift {} · reads content version {}",
            self.build, self.version
        )?;
        writeln!(
            f,
            "result   not loaded · {} · {}",
            errors_in_files(self.errors.len(), self.files()),
            self.outcome
        )?;
        writeln!(f)?;
        writeln!(f, "## Errors by rule")?;
        let mut by_rule: BTreeMap<&str, usize> = BTreeMap::new();
        for error in &self.errors {
            *by_rule.entry(error.problem.rule).or_default() += 1;
        }
        let mut rules: Vec<(&str, usize)> = by_rule.into_iter().collect();
        rules.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for line in rules.chunks(3) {
            let cells: Vec<String> = line
                .iter()
                .map(|(rule, count)| format!("{rule}  {count}"))
                .collect();
            writeln!(f, "{}", cells.join("    "))?;
        }
        writeln!(f)?;
        writeln!(f, "## Errors, by file and line")?;
        let mut index = 0;
        while index < self.errors.len() {
            let error = &self.errors[index];
            let mut same: Vec<String> = Vec::new();
            let mut next = index + 1;
            while next < self.errors.len() && repeats(error, &self.errors[next]) {
                same.push(self.errors[next].at.location(&self.errors[next].file));
                next += 1;
            }
            writeln!(
                f,
                "{}  {}",
                error.at.location(&error.file),
                error.at.within()
            )?;
            writeln!(f, "  rule      {}", error.problem.rule)?;
            writeln!(f, "  found     {}", error.problem.found)?;
            writeln!(f, "  expected  {}", error.problem.expected)?;
            if let Some(nearest) = &error.problem.nearest {
                writeln!(f, "  nearest   {nearest}")?;
            }
            if !same.is_empty() {
                writeln!(f, "  same in   {} more: {}", same.len(), same.join(", "))?;
            }
            index = next;
        }
        writeln!(f)?;
        write!(f, "## End · {}", words::counted(self.errors.len(), "error"))
    }
}

fn repeats(a: &LoadError, b: &LoadError) -> bool {
    a.at.within() == b.at.within()
        && a.problem.rule == b.problem.rule
        && a.problem.found == b.problem.found
        && a.problem.expected == b.problem.expected
        && a.file != b.file
}

fn errors_in_files(errors: usize, files: usize) -> String {
    format!(
        "{} in {}",
        words::counted(errors, "error"),
        words::counted(files, "file")
    )
}

pub(super) fn article(word: &str) -> &'static str {
    match word.chars().next() {
        Some('a' | 'e' | 'i' | 'o' | 'u') => "an",
        _ => "a",
    }
}

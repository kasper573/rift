//! A number worked out from the others of a row: columns by their titles, numbers, `+ - * /` and
//! brackets.

use std::ops::Range;
use std::sync::Arc;

use engine::core::script::ValueType;
use ui::expression::ExpressionLanguage;
use ui::going_on::{Way, WayListed, Ways};
use ui::signature::Signature;

use super::columns::{ColumnSource, SpreadsheetColumn};
use super::rows::SpreadsheetRow;
use crate::expression::kind_of;

#[derive(Clone, Debug)]
pub struct Formula {
    pub text: String,
    works: Work,
}

#[derive(Clone, Debug)]
enum Work {
    Number(f64),
    /// The number this column holds of the row.
    Column(Arc<SpreadsheetColumn>),
    Of(Box<Work>, char, Box<Work>),
}

/// Why a text writes no formula, and the stretch of it that is wrong.
#[derive(Clone, Debug)]
pub struct Misread {
    pub at: Range<usize>,
    pub said: String,
}

impl Formula {
    /// The formula `text` writes over `columns`, or why it can't be read.
    pub fn read(text: &str, columns: &[SpreadsheetColumn]) -> Result<Formula, Misread> {
        let mut reading = Reading {
            whole: text.trim_end(),
            left: text.trim(),
            columns,
        };
        let works = reading.sum()?;
        match reading.left {
            "" => Ok(Formula {
                text: text.trim().to_owned(),
                works,
            }),
            left => Err(reading.wrong(left.len(), format!("“{left}” can't stand there"))),
        }
    }

    pub fn worked(&self, row: &SpreadsheetRow) -> Option<f64> {
        work(&self.works, row).filter(|number| number.is_finite())
    }
}

/// The columns a formula of a table is typed among.
pub struct TableColumns<'a>(pub &'a [SpreadsheetColumn]);

impl ExpressionLanguage for TableColumns<'_> {
    fn wrong(&self, typed: &str) -> Option<Range<usize>> {
        let misread = Formula::read(typed, self.0).err()?;
        (!typed.trim().is_empty()).then_some(misread.at)
    }

    /// The titles of the columns of numbers that go on with what is typed since the last sign, or
    /// the signs where a value stands there.
    fn ways(&self, typed: &str, caret: usize, all: bool) -> Ways {
        let before = &typed[..caret];
        let since = before.rfind(SIGNS).map_or(0, |at| {
            at + before[at..].chars().next().map_or(0, char::len_utf8)
        });
        let begun = before[since..].trim_start();
        let begins = caret - begun.len();
        let is_whole = begun.is_empty() && before[..since].ends_with(')')
            || !begun.is_empty() && Formula::read(begun, self.0).is_ok();
        let number = || kind_of(ValueType::Number);
        if is_whole {
            let signs = SIGNS_OFFERED
                .iter()
                .filter(|_| all)
                .map(|(sign, means)| Way {
                    listed: WayListed::Signature(Signature::plain(*sign, Some(number()))),
                    means: (*means).to_owned(),
                    types: if before.ends_with(' ') {
                        format!("{sign} ")
                    } else {
                        format!(" {sign} ")
                    },
                });
            return Ways {
                stretch: caret..caret,
                heading: String::new(),
                ways: signs.collect(),
            };
        }
        if begun.is_empty() && !all {
            return Ways::default();
        }
        let begun = begun.to_lowercase();
        let goes_on = |title: &str| {
            let ends = title.rsplit_once(" · ").map(|(_, end)| end);
            std::iter::once(title)
                .chain(ends)
                .any(|name| name.to_lowercase().starts_with(&begun))
        };
        let columns = self.0.iter().filter(|column| {
            let is_file = !matches!(column.source, ColumnSource::Formula(_));
            column.numeric && is_file && goes_on(&column.title)
        });
        let ways = columns.map(|column| Way {
            listed: WayListed::Signature(Signature::plain(column.title.clone(), Some(number()))),
            means: column.about.clone().unwrap_or_default(),
            types: column.title.clone(),
        });
        Ways {
            stretch: begins..caret,
            heading: String::new(),
            ways: ways.collect(),
        }
    }
}

/// The signs a value begins after.
const SIGNS: [char; 8] = ['+', '-', '−', '*', '×', '/', '(', ')'];
const SIGNS_OFFERED: [(&str, &str); 4] = [
    ("+", "Added"),
    ("-", "Taken off"),
    ("*", "Times"),
    ("/", "Divided by"),
];

fn work(works: &Work, row: &SpreadsheetRow) -> Option<f64> {
    Some(match works {
        Work::Number(number) => *number,
        Work::Column(column) => column.number(row)?,
        Work::Of(left, sign, right) => {
            let (left, right) = (work(left, row)?, work(right, row)?);
            match sign {
                '+' => left + right,
                '-' => left - right,
                '*' => left * right,
                _ => left / right,
            }
        }
    })
}

struct Reading<'t> {
    /// All of it but the spaces it ends in.
    whole: &'t str,
    left: &'t str,
    columns: &'t [SpreadsheetColumn],
}

impl Reading<'_> {
    /// That the next `long` bytes are wrong, for the reason `said`.
    fn wrong(&self, long: usize, said: impl Into<String>) -> Misread {
        let begins = self.whole.len() - self.left.len();
        Misread {
            at: begins..begins + long,
            said: said.into(),
        }
    }

    fn sum(&mut self) -> Result<Work, Misread> {
        let mut made = self.product()?;
        while let Some(sign) = self.sign(&['+', '-', '−']) {
            made = Work::Of(Box::new(made), sign, Box::new(self.product()?));
        }
        Ok(made)
    }

    fn product(&mut self) -> Result<Work, Misread> {
        let mut made = self.one()?;
        while let Some(sign) = self.sign(&['*', '×', '/']) {
            made = Work::Of(Box::new(made), sign, Box::new(self.one()?));
        }
        Ok(made)
    }

    fn sign(&mut self, among: &[char]) -> Option<char> {
        let sign = self
            .left
            .chars()
            .next()
            .filter(|sign| among.contains(sign))?;
        self.skip(sign.len_utf8());
        Some(match sign {
            '−' => '-',
            '×' => '*',
            sign => sign,
        })
    }

    fn one(&mut self) -> Result<Work, Misread> {
        if self.sign(&['(']).is_some() {
            let made = self.sum()?;
            return match self.sign(&[')']) {
                Some(_) => Ok(made),
                None => Err(self.wrong(0, "A bracket is left open")),
            };
        }
        if self.sign(&['-', '−']).is_some() {
            let made = self.one()?;
            return Ok(Work::Of(Box::new(Work::Number(0.0)), '-', Box::new(made)));
        }
        let digits = |sign: char| sign.is_ascii_digit() || sign == '.';
        let end = self
            .left
            .find(|sign| !digits(sign))
            .unwrap_or(self.left.len());
        if end > 0 {
            let number = self.left[..end].parse();
            let number = number
                .map_err(|_| self.wrong(end, format!("“{}” is no number", &self.left[..end])))?;
            self.skip(end);
            return Ok(Work::Number(number));
        }
        self.field()
    }

    /// The column the text goes on with: the longest title that fits, as titles hold spaces, or the
    /// longest end of one where only one column has it, so nobody has to type what heads it.
    fn field(&mut self) -> Result<Work, Misread> {
        let begins = |title: &str| {
            let left = self.left.get(..title.len());
            left.is_some_and(|left| left.eq_ignore_ascii_case(title))
        };
        let numbers = || self.columns.iter().filter(|column| column.numeric);
        let whole = numbers()
            .map(|column| (column, column.title.as_str()))
            .filter(|(_, title)| begins(title))
            .max_by_key(|(_, title)| title.len());
        let ends =
            numbers().filter_map(|column| Some((column, column.title.rsplit_once(" · ")?.1)));
        let alone = |end: &str| ends.clone().filter(|(_, other)| *other == end).count() == 1;
        let by_end = ends
            .clone()
            .filter(|(_, end)| begins(end))
            .max_by_key(|(_, end)| end.len())
            .filter(|(_, end)| alone(end));
        let Some((found, typed)) = whole.or(by_end) else {
            let named = self.left.split(['+', '*', '/', '(', ')']).next();
            let named = named.unwrap_or_default().trim();
            return Err(match named {
                "" => self.wrong(0, "A number or the title of a column is missing"),
                named => {
                    let said = format!("No column of numbers is called “{named}”");
                    self.wrong(named.len(), said)
                }
            });
        };
        if let ColumnSource::Formula(_) = &found.source {
            let said = format!("“{}” is worked out itself", found.title);
            return Err(self.wrong(typed.len(), said));
        }
        let typed = typed.len();
        let column = Work::Column(Arc::new(found.clone()));
        self.skip(typed);
        Ok(column)
    }

    fn skip(&mut self, by: usize) {
        self.left = self.left[by..].trim_start();
    }
}

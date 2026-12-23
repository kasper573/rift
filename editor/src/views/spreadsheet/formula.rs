//! A number worked out from the others of a row: columns by their titles, numbers, `+ - * /` and
//! brackets.

use serde_json::Value;

use super::columns::{ColumnSource, SpreadsheetColumn, dig};
use super::rows::SpreadsheetRow;

#[derive(Clone, Debug)]
pub struct Formula {
    pub text: String,
    works: Work,
}

#[derive(Clone, Debug)]
enum Work {
    Number(f64),
    Field {
        module: Option<String>,
        path: Vec<String>,
    },
    Of(Box<Work>, char, Box<Work>),
}

impl Formula {
    /// The formula `text` writes over `columns`, or why it can't be read.
    pub fn read(text: &str, columns: &[SpreadsheetColumn]) -> Result<Formula, String> {
        let mut reading = Reading {
            left: text.trim(),
            columns,
        };
        let works = reading.sum()?;
        match reading.left {
            "" => Ok(Formula {
                text: text.trim().to_owned(),
                works,
            }),
            left => Err(format!("“{left}” can't stand there")),
        }
    }

    pub fn worked(&self, row: &SpreadsheetRow) -> Option<f64> {
        work(&self.works, row).filter(|number| number.is_finite())
    }
}

fn work(works: &Work, row: &SpreadsheetRow) -> Option<f64> {
    Some(match works {
        Work::Number(number) => *number,
        Work::Field { module, path } => {
            let of: &Value = match module {
                Some(tag) => row.module(tag)?,
                None => &row.value,
            };
            dig(of, path)?.as_f64()?
        }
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
    left: &'t str,
    columns: &'t [SpreadsheetColumn],
}

impl Reading<'_> {
    fn sum(&mut self) -> Result<Work, String> {
        let mut made = self.product()?;
        while let Some(sign) = self.sign(&['+', '-', '−']) {
            made = Work::Of(Box::new(made), sign, Box::new(self.product()?));
        }
        Ok(made)
    }

    fn product(&mut self) -> Result<Work, String> {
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

    fn one(&mut self) -> Result<Work, String> {
        if self.sign(&['(']).is_some() {
            let made = self.sum()?;
            return match self.sign(&[')']) {
                Some(_) => Ok(made),
                None => Err("a bracket is left open".to_owned()),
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
            let number = number.map_err(|_| format!("“{}” is no number", &self.left[..end]))?;
            self.skip(end);
            return Ok(Work::Number(number));
        }
        self.field()
    }

    /// The column the text goes on with: the longest title that fits, as titles hold spaces.
    fn field(&mut self) -> Result<Work, String> {
        let begins = |column: &&SpreadsheetColumn| {
            let title = self.left.get(..column.title.len());
            title.is_some_and(|title| title.eq_ignore_ascii_case(&column.title))
        };
        let numbers = self.columns.iter().filter(|column| column.numeric);
        let found = numbers
            .filter(begins)
            .max_by_key(|column| column.title.len());
        let Some(found) = found else {
            let named = self.left.split(['+', '*', '/', '(', ')']).next();
            let named = named.unwrap_or_default().trim();
            return Err(match named {
                "" => "a number or the title of a column is missing".to_owned(),
                named => format!("no column of numbers is called “{named}”"),
            });
        };
        let field = match &found.source {
            ColumnSource::First(path) => Work::Field {
                module: None,
                path: path.clone(),
            },
            ColumnSource::Module { tag, path } => Work::Field {
                module: Some(tag.clone()),
                path: path.clone(),
            },
            _ => return Err(format!("“{}” is worked out itself", found.title)),
        };
        self.skip(found.title.len());
        Ok(field)
    }

    fn skip(&mut self, by: usize) {
        self.left = self.left[by..].trim_start();
    }
}

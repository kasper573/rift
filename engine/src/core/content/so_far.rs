//! A thing read as far as it stands: one new effect without a file yet must not keep a tool from
//! showing a creature's hundred clothes. The least in the thing that holds what lacks is left out
//! of the read, and put back where it was when the thing is written.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use serde_json::Value;

use super::files::{FileShape, fields_file, fields_text, table_of, with_fields};
use super::identity::apart;
use super::load::{ContentFolder, WithoutLines, within};
use super::locate::escape;
use super::making::{PatchedFolder, least_there};
use super::reader::{FieldsFile, FolderReader, WrittenFiles};
use super::report::Weight;
use super::table::ContentFile;

/// A thing that lacks a value, without the least in it that holds what lacks.
pub struct ReadSoFar<Row> {
    pub row: Arc<Row>,
    path: String,
    /// What reads the folder as it is.
    folder: FolderReader,
    /// What reads the folder with the thing as `row` has it.
    without: FolderReader,
    /// The fields the thing's file states, and where in them what was left out is.
    stated: Value,
    left_out: BTreeSet<String>,
}

impl FolderReader {
    /// The content file at `path` without the least in it that holds what it lacks: none where
    /// nothing less than the whole of it lacks a value, where anything else is wrong with it, or
    /// where another file is to state what lacks.
    pub fn read_so_far<Row: ContentFile>(&self, path: &str) -> Option<ReadSoFar<Row>> {
        let loader = self.registry.loader_of::<Row>()?;
        if loader.shape() == FileShape::Row {
            return None;
        }
        let file = fields_file(path);
        let text = String::from_utf8(self.folder.read(&file).ok()?).ok()?;
        let stated: Value = serde_json::from_str(&fields_text(&file, &text)).ok()?;
        let mut left_out = BTreeSet::new();
        loop {
            let cut = WithoutLines::of(&stated, left_out.iter().map(String::as_str));
            let fields = serde_json::to_vec(&cut.value).ok()?;
            let bytes = with_fields(&file, &text, &fields).unwrap_or(fields);
            let patched = BTreeMap::from([(file.clone(), bytes.into())]);
            let folder: Arc<dyn ContentFolder> =
                Arc::new(PatchedFolder::over(self.folder.clone(), patched));
            let without = self.rereading(folder, std::slice::from_ref(&file));
            let parsed = without.parse_in(loader, path, without.scope());
            if parsed.errors.is_empty() {
                let row = Arc::from(parsed.row?.downcast::<Row>().ok()?);
                return Some(ReadSoFar {
                    row,
                    path: path.to_owned(),
                    folder: self.rereading(self.folder.clone(), &[]),
                    without,
                    stated,
                    left_out,
                });
            }
            for error in &parsed.errors {
                if error.problem.weight != Weight::Gap || error.file != file {
                    return None;
                }
                let least = least_there(&cut.value, error.at.pointer());
                if least.is_empty() {
                    return None;
                }
                left_out.insert(cut.was_at(least));
            }
        }
    }
}

impl<Row: ContentFile> ReadSoFar<Row> {
    /// The files of the thing once it is `row`, a change of the row read, as
    /// [`FolderReader::write`] gives them: what was left out stands in them where it stood, but
    /// for what lay in a part that `row` no longer has.
    pub fn write(&self, row: &Row) -> io::Result<WrittenFiles> {
        let file = fields_file(&self.path);
        let before = self.without.write(&self.path, &*self.row)?;
        let mut written = self.without.write(&self.path, row)?;
        let after = written.files.remove(&file);
        written.removed.retain(|removed| *removed != file);
        match self.put_back(before.files.get(&file).map(Vec::as_slice), after.as_deref())? {
            FieldsFile::Holds(bytes) => {
                written.files.insert(file, bytes);
            }
            FieldsFile::Gone => written.removed.push(file),
        }
        Ok(written)
    }

    /// The file of the thing's fields once it is `row`, as [`FolderReader::write_fields`] gives
    /// it, with what was left out as [`Self::write`] has it.
    pub fn write_fields(&self, row: &Row) -> io::Result<(String, Vec<u8>)> {
        let (file, before) = self.without.write_fields(&self.path, &*self.row)?;
        let (_, after) = self.without.write_fields(&self.path, row)?;
        match self.put_back(Some(&before), Some(&after))? {
            FieldsFile::Holds(bytes) => Ok((file, bytes)),
            FieldsFile::Gone => Err(io::Error::other(format!("{file} was not written"))),
        }
    }

    /// The file of the thing's fields that `after` makes of what it was `before`, with what was
    /// left out put back.
    fn put_back(&self, before: Option<&[u8]>, after: Option<&[u8]>) -> io::Result<FieldsFile> {
        let mut own = self.own_of(after);
        let put_back = PutBack {
            left_out: &self.left_out,
        };
        put_back.fill(&self.stated, &self.own_of(before), &mut own, "");
        let base = self.folder.scope().header_at(&self.path);
        let base = base.and_then(|header| header.based_on);
        (self.folder.fields_file(&self.path, base, own))
            .ok_or_else(|| io::Error::other(format!("{} was not written", fields_file(&self.path))))
    }

    /// The type's own fields as `bytes`, the file of them, holds them.
    fn own_of(&self, bytes: Option<&[u8]>) -> Value {
        let file = fields_file(&self.path);
        let text = bytes.map_or_default(|bytes| String::from_utf8_lossy(bytes).into_owned());
        let fields = if text.is_empty() {
            Value::Object(Default::default())
        } else {
            serde_json::from_str(&fields_text(&file, &text)).unwrap_or_default()
        };
        let heads = table_of(&self.path)
            .and_then(|table| self.folder.registry.loader_named(table))
            .map_or_default(|loader| loader.heads());
        apart(fields, heads).map_or_default(|filed| filed.own)
    }
}

/// Puts what a read left out back into what became of the rest.
struct PutBack<'a> {
    left_out: &'a BTreeSet<String>,
}

impl PutBack<'_> {
    /// `stated` is what the file has at `at`, `before` the same without what was left out, and
    /// `after` what became of that.
    fn fill(&self, stated: &Value, before: &Value, after: &mut Value, at: &str) {
        match (stated, after) {
            (Value::Object(stated), Value::Object(after)) => {
                for (key, held) in stated {
                    let at = format!("{at}/{}", escape(key));
                    if self.left_out.contains(&at) {
                        after.entry(key.clone()).or_insert_with(|| held.clone());
                    } else if self.any_in(&at) {
                        let empty = emptied(held);
                        let before = before.get(key);
                        // A list may be gone for holding nothing any more. An entry is taken away.
                        if before.is_some_and(Value::is_object) && !after.contains_key(key) {
                            continue;
                        }
                        let after = after.entry(key.clone()).or_insert_with(|| empty.clone());
                        self.fill(held, before.unwrap_or(&empty), after, &at);
                    }
                }
            }
            (Value::Array(stated), Value::Array(after)) => {
                let nothing = Vec::new();
                let before = before.as_array().unwrap_or(&nothing);
                let went = went(before, after);
                let mut read = 0;
                let mut next = 0;
                let mut returning: Vec<(usize, Value)> = Vec::new();
                for (index, held) in stated.iter().enumerate() {
                    let at = format!("{at}/{index}");
                    if self.left_out.contains(&at) {
                        returning.push((next, held.clone()));
                        continue;
                    }
                    if let Some(now) = went.get(read).copied().flatten() {
                        next = now + 1;
                        if self.any_in(&at) {
                            self.fill(held, &before[read], &mut after[now], &at);
                        }
                    }
                    read += 1;
                }
                returning.sort_by_key(|(index, _)| *index);
                for (index, held) in returning.into_iter().rev() {
                    after.insert(index, held);
                }
            }
            _ => {}
        }
    }

    fn any_in(&self, at: &str) -> bool {
        self.left_out.iter().any(|left| within(left, at))
    }
}

/// Where each line of `before` stands in `after`, a change of it: a line that is as it was where
/// that is, one that changed where it stood, and one that is gone nowhere.
fn went(before: &[Value], after: &[Value]) -> Vec<Option<usize>> {
    let mut taken = vec![false; after.len()];
    let mut went: Vec<Option<usize>> = before
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let same = |at: &usize| !taken[*at] && after[*at] == *line;
            let at = Some(index)
                .filter(|index| *index < after.len())
                .into_iter()
                .chain(0..after.len())
                .find(same)?;
            taken[at] = true;
            Some(at)
        })
        .collect();
    if after.len() >= before.len() {
        for (index, at) in went.iter_mut().enumerate() {
            if at.is_none() && !taken[index] {
                taken[index] = true;
                *at = Some(index);
            }
        }
    }
    went
}

/// What `held` is with nothing in it.
fn emptied(held: &Value) -> Value {
    match held {
        Value::Array(_) => Value::Array(Vec::new()),
        _ => Value::Object(Default::default()),
    }
}

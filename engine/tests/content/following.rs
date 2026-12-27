//! Content brought along with its files holds what a load of them does, whatever was changed: what
//! a view draws from the frame an edit is made on is what the load that judges it comes to.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use engine::core::content::files::{SETTINGS, table_of};
use engine::core::content::{
    Content, FileShape, FolderReader, Followed, LoadPurpose, MadeBefore, MemoryFolder, RULES_FILE,
    SETTINGS_FILE, default_file, fields_file,
};
use engine::core::math::Rng;
use engine::core::script::Scripts;
use engine::systems::actor::BodyDef;
use engine::systems::actor::model::ActorModel;
use engine::systems::actor::pieces::Pieces;
use engine::systems::area::{self, AreaDef};
use engine::systems::emote::EmoteRow;
use engine::systems::{load_making, registry};
use rayon::prelude::*;
use serde_json::{Value, json};
use testkit::{drawn_seed, held_otherwise, one_of_each, path, png};

/// Edits of every type are made one upon another, among edits of any other: of the values, the lines
/// and the places in a list its files hold, and of whole things, taken out, copied or called
/// something else. An edit the load refuses isn't made, though the content follows it until then,
/// and some are taken back. An edit is checked first and what that read is taken as it is, as an
/// editor does; one taken back is read again.
#[test]
fn content_that_follows_its_files_holds_what_a_load_of_them_does() {
    let files = one_of_each().folder();
    let opened = loaded(&files, None).expect("the game loads");
    let told = opened.told(registry()).into_iter();
    let empty = told.filter(|(_, told)| told.pieces.is_empty());
    let empty: Vec<&str> = empty.map(|(name, _)| name).collect();
    assert!(empty.is_empty(), "the game holds none of {empty:?}");
    let edits = edits_of(&files);
    let seed = drawn_seed();
    let tables = registry().shapes().tables.iter();
    let tables: Vec<&str> = tables
        .map(|shape| &*shape.table)
        .chain([SETTINGS])
        .collect();
    let walks = tables.par_iter().enumerate().map(|(at, table)| {
        let rng = Rng::for_world(seed, at as u64);
        walk((&opened, files.clone()), (table, &edits), rng)
    });
    let wrong: Vec<String> = walks.flatten().collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An edit works out again what rests on what it changed, and nothing else: the areas, the bodies and
/// the scripts of a game stand on as they were when an emote is called something else.
#[test]
fn what_rests_on_nothing_an_edit_changed_is_not_worked_out_again() {
    let files = one_of_each().folder();
    let before = loaded(&files, None).expect("the game loads");
    let mut now = files.clone();
    let rules = now.files.get_mut(RULES_FILE).expect("the rules");
    let mut lists: Value = serde_json::from_slice(rules).expect("json");
    lists["emotes"][0]["name"] = json!("Greet");
    *rules = lists.to_string().into_bytes().into();
    let reader = FolderReader::new(registry(), Arc::new(now));
    let followed = reader.following(&before, &[RULES_FILE.to_owned()], Vec::new(), |_| None);
    let after = followed.content;

    let named = |content: &Content| {
        let emotes = content.table::<EmoteRow>().rows();
        emotes
            .map(|emote| emote.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_ne!(named(&before), named(&after));
    for area in before.ids::<AreaDef>() {
        let [was, is] = [&before, &after].map(|content| area::shared(content, area));
        assert!(Arc::ptr_eq(was, is), "{}", area.path(&before));
    }
    for body in before.ids::<BodyDef>() {
        let [was, is] = [&before, &after].map(|content| ActorModel::get(content, body));
        assert!(std::ptr::eq(was, is), "{}", body.path(&before));
    }
    let [was, is] = [&before, &after].map(|content| content.built::<Scripts>());
    assert!(!was.0.is_empty());
    for (owner, was) in was.0.iter() {
        let is = is.of(*owner);
        let same = was.iter().zip(is).all(|(was, is)| Arc::ptr_eq(was, is));
        assert!(was.len() == is.len() && same, "{owner:?}");
    }
}

/// A scene is read again only once its own file changed, however large it is and whatever else of its
/// area did.
#[test]
fn an_area_that_changed_otherwise_holds_the_scene_it_was_read_with() {
    let files = one_of_each().folder();
    let before = loaded(&files, None).expect("the game loads");
    let area = before.ids::<AreaDef>().next().expect("an area");
    let config = fields_file(area.path(&before));
    let mut now = files.clone();
    let fields = now.files.get_mut(&config).expect("its fields");
    let mut own: Value = serde_json::from_slice(fields).expect("json");
    own["name"] = json!("Elsewhere");
    *fields = own.to_string().into_bytes().into();

    let Followed { content, left } = followed(&before, (&files, &now), true);

    assert!(left.is_empty(), "{left:?}");
    let [was, is] = [&before, &content].map(|content| area.get(content));
    assert_eq!(is.name.to_string(), "Elsewhere");
    assert!(Arc::ptr_eq(&was.scene, &is.scene));
}

/// What breaks a rule it is held to on its own, by its files or by what its type's default file
/// states, stands as it did until a load refuses it: whatever draws or reads it counts on that rule.
#[test]
fn what_breaks_a_rule_of_its_own_stands_as_it_did() {
    let game = || {
        one_of_each().edit("class", "hero", |hero| {
            hero.as_object_mut().expect("fields").remove("xp");
        })
    };
    let files = game().folder();
    let before = loaded(&files, None).expect("the game loads");
    let late = |class: &mut Value| class["xp"] = json!([5]);
    let hero = path("class", "hero");
    let cases = [
        ("a class", game().edit("class", "hero", late), &*hero),
        (
            "every class by default",
            game().edit_default("class", late),
            &*hero,
        ),
        (
            "the settings",
            game().edit_settings(|settings| settings["player"]["classes"] = json!([])),
            SETTINGS_FILE,
        ),
    ];
    for (case, broken, thing) in cases {
        let broken = broken.folder();
        let load = loaded(&broken, Some(&before));
        assert!(load.is_err(), "{case}: a load takes it");
        let Followed { content, left } = followed(&before, (&files, &broken), false);
        assert!(left.contains(thing), "{case}: {left:?}");
        let differs = held_otherwise(&before, &content);
        assert!(differs.is_empty(), "{case}: {differs:#?}");
    }
}

/// A body that stands as it did wears what it did, though another gains a piece in the same edit
/// that comes before its own.
#[test]
fn what_stands_as_it_did_wears_what_it_did_whatever_others_gain() {
    let files = one_of_each().folder();
    let before = loaded(&files, None).expect("the game loads");
    let broken = one_of_each()
        .pieces("beast", "torso", &["apron"])
        .edit("body", "hero", |hero| {
            hero["plays"]["wave"] = json!("nothing")
        });
    let broken = broken.folder();
    let hero = path("body", "hero");
    let Followed { content, left } = followed(&before, (&files, &broken), false);
    assert!(left.contains(&hero), "{left:?}");
    let worn = |content: &Content| {
        let pieces = content.built::<Pieces>();
        let body = content.by_path::<BodyDef>(&hero).expect("the hero's body");
        let body = ActorModel::get(content, body);
        let known = body.wardrobe().into_iter().map(|(piece, _)| piece);
        let worn = body.wears().iter().copied();
        worn.chain(known)
            .map(|piece| pieces.name(piece).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        content.built::<Pieces>().len(),
        before.built::<Pieces>().len() + 1
    );
    assert_eq!(worn(&content), worn(&before));
}

/// How many edits of each type a load takes.
const EDITS: usize = 3;

/// What `opened`, the game of `files`, holds otherwise than as loaded after edits of the type
/// `table`, and of any, picked from `edits`.
fn walk(
    (opened, mut files): (&Content, MemoryFolder),
    (table, edits): (&str, &[Edit]),
    mut rng: Rng,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut content = opened.clone();
    let of_it = edits
        .iter()
        .filter(|edit| edit.table().as_deref() == Some(table));
    let mut of_it: Vec<&Edit> = of_it.collect();
    let mut taken = 0;
    while taken < EDITS && !of_it.is_empty() {
        let any = rng.rand_range(0..2) == 0;
        let edit = if any {
            rng.choose(edits).expect("edits")
        } else {
            of_it.swap_remove(rng.rand_range(0..of_it.len() as u32) as usize)
        };
        let ways = edit.ways(&files).into_iter();
        let made = ways.map(|way| (loaded(&way, Some(&content)), way));
        let mut made: Vec<_> = made.into_iter().collect();
        let Some(taken_at) = made.iter().position(|(load, _)| load.is_ok()) else {
            if let Some((_, refused)) = made.last() {
                let followed = followed(&content, (&files, refused), false);
                followed.content.told(registry());
            }
            continue;
        };
        let (Ok(load), now) = made.swap_remove(taken_at) else {
            continue;
        };
        taken += usize::from(!any);
        content = follow((&content, &files), (load, &now), (edit, false), &mut wrong);
        if rng.rand_range(0..4) == 0 {
            let load = loaded(&files, Some(&content)).expect("it loaded before");
            content = follow((&content, &now), (load, &files), (edit, true), &mut wrong);
        } else {
            files = now;
        }
    }
    assert!(taken > 0, "a load takes no edit of the type {table}");
    wrong
}

/// `content`, made of the files `was`, brought to `files` as an editor does, `load` being what a
/// load makes of those: notes in `wrong` what it holds otherwise, and goes on from the load then.
fn follow(
    (content, was): (&Content, &MemoryFolder),
    (load, files): (Content, &MemoryFolder),
    (edit, taken_back): (&Edit, bool),
    wrong: &mut Vec<String>,
) -> Content {
    let edit = format!("{edit:?}{}", if taken_back { " taken back" } else { "" });
    // What stands in for a thing that lacks a value can rest on rules a load alone holds the game
    // to: whoever follows the files takes it from the load.
    if load.stands_in() {
        return load;
    }
    let followed = followed(content, (was, files), taken_back);
    let left = followed
        .left
        .iter()
        .map(|thing| format!("{edit}: {thing} stands as it did"));
    let differs = held_otherwise(&load, &followed.content);
    let differs: Vec<String> = left
        .chain(differs.iter().map(|what| format!("{edit}: {what}")))
        .collect();
    let alike = differs.is_empty();
    wrong.extend(differs);
    if alike { followed.content } else { load }
}

/// `content`, made of the files `was`, brought to `files` with what checking those that differ read
/// of them, or `unread`.
fn followed(
    content: &Content,
    (was, files): (&MemoryFolder, &MemoryFolder),
    unread: bool,
) -> Followed {
    let all: BTreeSet<&String> = was.files.keys().chain(files.files.keys()).collect();
    let changed = all
        .into_iter()
        .filter(|file| was.files.get(*file) != files.files.get(*file));
    let changed: Vec<String> = changed.cloned().collect();
    let reader = FolderReader::new(registry(), Arc::new(files.clone()));
    let read = if unread {
        Vec::new()
    } else {
        reader.check(&changed).read
    };
    reader.following(content, &changed, read, |_| None)
}

/// The game `files` hold as a load has it for whoever worked on it as it stood in `held`.
fn loaded(files: &MemoryFolder, held: Option<&Content>) -> Result<Content, String> {
    let folder = Arc::new(files.clone());
    let before = MadeBefore {
        held: held.cloned(),
        ..MadeBefore::default()
    };
    load_making(
        folder,
        "it did not load",
        LoadPurpose::Check,
        before,
        |_| None,
    )
    .map_err(|report| report.to_string())
}

#[derive(Clone, Debug)]
enum Edit {
    /// The value at a place of a file, made another.
    Change(String, String),
    TakeOut(String, String),
    /// An entry of a list, put first.
    PutFirst(String, String),
    /// A thing or a file of media, with its files.
    Delete(String),
    Copy(String),
    Rename(String),
    /// A picture, made another.
    Repaint(String),
}

fn edits_of(folder: &MemoryFolder) -> Vec<Edit> {
    let mut edits = Vec::new();
    let mut things = BTreeSet::new();
    for (file, bytes) in &folder.files {
        if let Ok(fields) = serde_json::from_slice::<Value>(bytes) {
            places(&fields, String::new(), &mut |pointer, listed| {
                edits.push(Edit::Change(file.clone(), pointer.to_owned()));
                edits.push(Edit::TakeOut(file.clone(), pointer.to_owned()));
                if listed {
                    edits.push(Edit::PutFirst(file.clone(), pointer.to_owned()));
                }
            });
        }
        if file.ends_with(".png") && table_of(file).is_none() {
            edits.push(Edit::Repaint(file.clone()));
        }
        things.extend(thing_of(file));
    }
    for thing in things {
        edits.push(Edit::Delete(thing.clone()));
        edits.push(Edit::Copy(thing.clone()));
        edits.push(Edit::Rename(thing));
    }
    edits
}

/// The thing `file` is of, a file of media going by itself: nothing where it is the settings', the
/// rules' or a type's default.
fn thing_of(file: &str) -> Option<String> {
    let ends = file.match_indices(['/', '.']).map(|(at, _)| &file[..at]);
    let thing = ends.chain([file]).find(|path| table_of(path).is_some());
    let thing = thing.unwrap_or(file);
    let is_none = [RULES_FILE, SETTINGS_FILE].contains(&file)
        || table_of(thing).is_some_and(|table| default_file(table) == file);
    let shape = table_of(thing).and_then(|table| registry().shape_of(table));
    let whole =
        shape.is_some_and(|shape| !shape.leaves_extension_out() && shape != FileShape::Bundle);
    (!is_none).then(|| if whole { file } else { thing }.to_owned())
}

/// Calls `each` with every place in `value` and whether it is an entry of a list after its first.
fn places(value: &Value, at: String, each: &mut impl FnMut(&str, bool)) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let at = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                each(&at, false);
                places(value, at, each);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                let at = format!("{at}/{index}");
                each(&at, index > 0);
                places(value, at, each);
            }
        }
        _ => {}
    }
}

/// The files of a game, by path.
type Files = BTreeMap<String, Arc<[u8]>>;

impl Edit {
    /// The type the edit is of, where it is of one.
    fn table(&self) -> Option<String> {
        match self {
            Edit::Change(file, pointer)
            | Edit::TakeOut(file, pointer)
            | Edit::PutFirst(file, pointer) => {
                let list = pointer.split('/').nth(1).unwrap_or_default();
                let listed = registry()
                    .shape_of(list)
                    .is_some_and(|shape| shape.is_row());
                if listed {
                    return Some(list.to_owned());
                }
                table_of(&thing_of(file).unwrap_or(file.clone())).map(str::to_owned)
            }
            Edit::Delete(thing) | Edit::Copy(thing) | Edit::Rename(thing) => {
                table_of(thing).map(str::to_owned)
            }
            Edit::Repaint(_) => None,
        }
    }

    /// The files after the edit, in each way it may be made of `folder` as it stands: none where
    /// what it is of is gone.
    fn ways(&self, folder: &MemoryFolder) -> Vec<MemoryFolder> {
        let made = |edit: &dyn Fn(&mut Files)| {
            let mut now = folder.clone();
            edit(&mut now.files);
            now
        };
        let rewritten = |file: &str, change: &dyn Fn(&mut Value) -> Option<()>| {
            let mut fields = serde_json::from_slice(folder.files.get(file)?).ok()?;
            change(&mut fields)?;
            let bytes = serde_json::to_vec_pretty(&fields).expect("json");
            Some(made(&|files| {
                files.insert(file.to_owned(), bytes.clone().into());
            }))
        };
        match self {
            Edit::Change(file, pointer) => {
                let fields = folder
                    .files
                    .get(file)
                    .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
                let was = fields.as_ref().and_then(|fields| fields.pointer(pointer));
                let others = was.map_or_else(Vec::new, |was| others(was, folder));
                let others = others.iter().filter_map(|to| {
                    rewritten(file, &|fields| {
                        *fields.pointer_mut(pointer)? = to.clone();
                        Some(())
                    })
                });
                others.collect()
            }
            Edit::TakeOut(file, pointer) => {
                Vec::from_iter(rewritten(file, &|fields| taken(fields, pointer).map(drop)))
            }
            Edit::PutFirst(file, pointer) => Vec::from_iter(rewritten(file, &|fields| {
                let entry = taken(fields, pointer)?;
                let (list, _) = pointer.rsplit_once('/')?;
                fields.pointer_mut(list)?.as_array_mut()?.insert(0, entry);
                Some(())
            })),
            Edit::Delete(thing) => {
                let gone = made(&|files| files.retain(|file, _| !is_of(thing, file)));
                Vec::from_iter((gone.files.len() < folder.files.len()).then_some(gone))
            }
            Edit::Copy(thing) => Vec::from_iter(self::moved(folder, thing, |files, file, copy| {
                let bytes = files[file].clone();
                files.insert(copy, bytes);
            })),
            Edit::Rename(thing) => {
                let renamed = self::moved(folder, thing, |files, file, renamed| {
                    let bytes = files.remove(file).expect("a file of it");
                    files.insert(renamed, bytes);
                });
                let renamed = renamed.map(|mut folder| {
                    for bytes in folder.files.values_mut() {
                        if let Ok(text) = std::str::from_utf8(bytes)
                            && text.contains(&**thing)
                        {
                            *bytes = text
                                .replace(&**thing, &renamed_to(thing))
                                .into_bytes()
                                .into();
                        }
                    }
                    folder
                });
                Vec::from_iter(renamed)
            }
            Edit::Repaint(file) => {
                let is_there = folder.files.contains_key(file);
                Vec::from_iter(is_there.then(|| {
                    made(&|files| {
                        files.insert(file.clone(), png(4, 2).into());
                    })
                }))
            }
        }
    }
}

/// `folder` once `each` has each file of `thing` go by what it is once the thing is called
/// something else.
fn moved(
    folder: &MemoryFolder,
    thing: &str,
    each: impl Fn(&mut Files, &str, String),
) -> Option<MemoryFolder> {
    let mut now = folder.clone();
    let of_it: Vec<&String> = folder
        .files
        .keys()
        .filter(|file| is_of(thing, file))
        .collect();
    if of_it.is_empty() || folder.files.contains_key(&renamed_to(thing)) {
        return None;
    }
    let (from, to) = (stem(thing), stem(&renamed_to(thing)).to_owned());
    for file in of_it {
        each(&mut now.files, file, file.replacen(from, &to, 1));
    }
    Some(now)
}

/// `thing` by its path without what tells its type.
fn stem(thing: &str) -> &str {
    let folder = thing.rfind('/').map_or(0, |at| at + 1);
    let name = thing[folder..]
        .find('.')
        .map_or(thing.len(), |at| folder + at);
    &thing[..name]
}

fn renamed_to(thing: &str) -> String {
    let stem = stem(thing);
    format!("{stem}_other{}", &thing[stem.len()..])
}

/// Whether `file` is of `thing`: the thing's own, or one in its folder or beside its media.
fn is_of(thing: &str, file: &str) -> bool {
    let rest = file.strip_prefix(thing);
    rest.is_some_and(|rest| {
        rest.is_empty() || (rest.starts_with(['/', '.']) && table_of(thing).is_some())
    })
}

/// The value at `pointer`, taken out of `fields`.
fn taken(fields: &mut Value, pointer: &str) -> Option<Value> {
    let (holder, key) = pointer.rsplit_once('/')?;
    match fields.pointer_mut(holder)? {
        Value::Object(fields) => fields.remove(&key.replace("~1", "/").replace("~0", "~")),
        Value::Array(items) => {
            let index = key.parse().ok().filter(|index| *index < items.len())?;
            Some(items.remove(index))
        }
        _ => None,
    }
}

/// What else `was` may be: a load tells which of them it takes.
fn others(was: &Value, folder: &MemoryFolder) -> Vec<Value> {
    match was {
        Value::Bool(was) => vec![json!(!was)],
        Value::Number(was) if was.is_i64() || was.is_u64() => {
            let was = was.as_i64().expect("a whole number");
            vec![json!(was + 1), json!(was - 1)]
        }
        Value::Number(was) => {
            let was = was.as_f64().expect("a number");
            vec![json!(was * 0.5 + 0.125), json!(was + 1.0)]
        }
        Value::String(was) => {
            let mut others: Vec<Value> =
                alike(was, folder).into_iter().map(Value::String).collect();
            others.push(json!(format!("{was} so")));
            others
        }
        Value::Null | Value::Array(_) | Value::Object(_) => Vec::new(),
    }
}

/// What a value naming `named` could name in its place: things of the same type, files of the same
/// kind of media, words of the same list.
fn alike(named: &str, folder: &MemoryFolder) -> Vec<String> {
    let kind = |path: &str| path[stem(path).len()..].to_owned();
    let things: HashSet<String> = folder
        .files
        .keys()
        .filter_map(|file| thing_of(file))
        .collect();
    if things.contains(named) {
        let mut alike = Vec::from_iter(
            things
                .into_iter()
                .filter(|thing| thing != named && kind(thing) == kind(named)),
        );
        alike.sort();
        return alike;
    }
    let lists = folder
        .files
        .values()
        .filter_map(|bytes| serde_json::from_slice::<Value>(bytes).ok());
    let mut alike = Vec::new();
    for file in lists {
        for list in file
            .as_object()
            .into_iter()
            .flat_map(|fields| fields.values())
        {
            let words = list.as_array().into_iter().flatten();
            let words: Vec<&str> = words.filter_map(|row| row.get("word")?.as_str()).collect();
            if words.contains(&named) {
                alike.extend(
                    words
                        .into_iter()
                        .filter(|word| *word != named)
                        .map(str::to_owned),
                );
            }
        }
    }
    alike
}

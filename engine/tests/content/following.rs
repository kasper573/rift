//! Content brought along with its files holds what a load of them does, whatever was changed: what
//! a view draws from the frame an edit is made on is what the load that judges it comes to.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::{Arc, LazyLock};

use engine::core::content::bundle::{Bundle, PartSpec};
use engine::core::content::files::{SETTINGS, table_of};
use engine::core::content::{
    self, BundlePartLists, Content, ContentFile, ContentFolder, ContentRegistry, ContentScope,
    FileHash, FileHashes, FileShape, FileVersion, FolderEntry, FolderReader, Followed, LoadError,
    LoadPurpose, LoadStep, LoadWarnings, Loading, MadeBefore, MemoryFolder, RULES_FILE, RowCheck,
    SETTINGS_FILE, default_file, fields_file,
};
use engine::core::ground::{GroundSize, Heightfield, TileKey};
use engine::core::math::{Rect, Rng, Size};
use engine::core::script::Scripts;
use engine::core::units::Meters;
use engine::core::vfx::VfxShaderDef;
use engine::systems::actor::BodyDef;
use engine::systems::actor::model::ActorModel;
use engine::systems::actor::pieces::Pieces;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{self, AreaDef, TerrainDef};
use engine::systems::class::ClassDef;
use engine::systems::emote::EmoteRow;
use engine::systems::liquid::LiquidDef;
use engine::systems::memory::MemoryDef;
use engine::systems::{load_making, registry, settled_tables};
use serde_json::{Value, json};
use testkit::{
    HEIGHTS, Map, YARD, all_standing, at_once, drawn_seed, during, held_otherwise, one_of_each,
    path, png,
};

use crate::support::game;

/// Edits of every type are made one upon another, among edits of any other: of the values, the lines
/// and the places in a list its files hold, and of whole things, taken out, copied or called
/// something else. An edit the load refuses isn't made, though the content follows it until then,
/// and some are taken back. An edit is checked first and what that read is taken as it is, as an
/// editor does; one taken back is read again. Whether a load takes an edit, all it tells of the game
/// with it and all it reads of its files is what one that knows nothing of the game before comes to.
/// The first edit of each type copies one of its things, since a load numbers those after it anew.
#[test]
fn content_that_follows_its_files_holds_what_a_load_of_them_does() {
    let files = one_of_each().folder();
    let opened = loaded(&files, None).expect("the game loads");
    let told = opened.told(registry()).into_iter();
    let empty = told.filter(|(_, told)| told.pieces.is_empty());
    let empty: Vec<&str> = empty.map(|(name, _)| name).collect();
    assert!(empty.is_empty(), "the game holds none of {empty:?}");
    let edits = edits_of(&files);
    let tables = registry().shapes().tables.iter();
    let tables: Vec<&str> = tables
        .map(|shape| &*shape.table)
        .chain([SETTINGS])
        .collect();
    let seeds = [KNOWN_SEED, drawn_seed()].into_iter();
    let walks = seeds.flat_map(|seed| {
        (0..)
            .zip(&tables)
            .map(move |(at, table)| (seed, at, *table))
    });
    let walks = at_once(walks.collect(), |&(seed, at, table)| {
        let rng = Rng::for_world(seed, at);
        walk((&opened, files.clone()), (table, &edits), rng)
    });
    let wrong: Vec<String> = walks.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An edit works out again what rests on what it changed, and nothing else: the areas, the bodies and
/// the scripts of a game stand on as they were when an emote is called something else.
#[test]
fn what_rests_on_nothing_an_edit_changed_is_not_worked_out_again() {
    let files = one_of_each().folder();
    let before = loaded(&files, None).expect("the game loads");
    let now = with_the_emote_renamed(&files);
    let after = followed(&before, (&files, &now), true).content;

    assert_ne!(emotes(&before), emotes(&after));
    for area in before.ids::<AreaDef>() {
        let [was, is] = [&before, &after].map(|content| area::shared(content, area));
        assert!(Arc::ptr_eq(was, is), "{}", area.path(&before));
    }
    for body in before.ids::<BodyDef>() {
        let [was, is] = [&before, &after].map(|content| ActorModel::get(content, body));
        assert!(std::ptr::eq(was, is), "{}", body.path(&before));
    }
    assert_eq!(bound_again(&before, &after), Vec::<String>::new());
}

/// The load that judges an edit takes the scripts as an earlier one bound them, but for those that rest
/// on what changed and those something was told of, which it tells again.
#[test]
fn a_load_binds_only_the_scripts_an_edit_reaches() {
    let whole = one_of_each().folder();
    let unread = json!({ "script": { "nodes": {
        "begins": { "when_started": {}, "to": { "next": "waits" } },
        "waits": { "wait": { "seconds": 1 }, "reads": { "whose": { "begins": "sharer" } } },
    } } });
    let flawed = one_of_each().routine("waits", unread).folder();
    let added = |files: &MemoryFolder| {
        let mut now = files.clone();
        let sword = now.files[&path("item", "sword")].clone();
        now.files.insert(path("item", "another"), sword);
        now
    };
    type Edited<'e> = &'e dyn Fn(&MemoryFolder) -> MemoryFolder;
    let cases: [(&str, &MemoryFolder, Edited, bool); 4] = [
        ("renamed", &whole, &with_the_emote_renamed, false),
        ("renamed, flawed", &flawed, &with_the_emote_renamed, true),
        ("added", &whole, &added, false),
        ("added, flawed", &flawed, &added, true),
    ];
    for (case, files, edited, flawed) in cases {
        let before = loaded(files, None).expect(case);
        assert_eq!(!before.flaws().is_empty(), flawed, "{case}");
        let now = edited(files);
        let held = followed(&before, (files, &now), true).content;
        let judged = loaded(&now, Some(&InHand::edited(&before, &held))).expect(case);

        assert_eq!(
            told(&Ok(judged.clone())),
            told(&loaded(&now, None)),
            "{case}"
        );
        let again = bound_again(&before, &judged);
        let of_flaws = |owner: &String| owner.contains(&path("npc", "boar"));
        assert!(again.iter().all(of_flaws), "{case}: {again:?}");
        assert_eq!(!again.is_empty(), flawed, "{case}");
    }
}

/// The memories of a list stand on as they were when a thing that another of them is called by is found at
/// another path, where the list names it, or is called something else, for a load that follows the files
/// and for one that judges them alike.
#[test]
fn a_memory_stands_as_it_did_when_what_another_of_its_list_is_called_by_is_renamed() {
    let list = |item: &str| {
        let got = format!("Got <ref>{}</ref>", path("item", item));
        json!({
            "name": "The hall",
            "memories": [{ "word": "got", "name": got }, { "word": "visits", "name": "Visits" }],
        })
    };
    let game = |item: &str, name: &str| {
        one_of_each()
            .item(item, json!({ "name": name, "category": "material" }))
            .row("memory_list", "hall", list(item))
            .folder()
    };
    let files = game("molar", "Molar");
    let before = loaded(&files, None).expect("the game loads");
    let [got, visits] = ["got", "visits"].map(|word| {
        let memory = before.by_path::<MemoryDef>(word);
        memory.expect("the memory")
    });
    for now in [game("grinder", "Molar"), game("molar", "Grinder")] {
        let following = followed(&before, (&files, &now), false).content;
        let in_hand = InHand::edited(&before, &following);
        let judged = loaded(&now, Some(&in_hand)).expect("the game loads");
        let anew = loaded(&now, None).expect("the game loads");
        for content in [&following, &judged] {
            let [is, reads] = [content, &anew].map(|content| got.get(content).name.to_string());
            assert_eq!(is, reads);
            assert!(std::ptr::eq(visits.get(&before), visits.get(content)));
        }
    }
}

/// What a load found wrong it tells again for as long as it stands, whatever else is edited: of a thing
/// that is a media file or a source beside its fields, and of what a thing's default file states.
#[test]
fn what_is_wrong_is_told_again_by_a_load_that_keeps_the_rest() {
    fn finds_wrong<Row: ContentFile>(loading: &mut Loading, at: &str) {
        if !loading.any_differ::<Row>() {
            return;
        }
        let content = loading.content();
        for (id, _) in loading.standing::<Row>(&content) {
            let mut check = RowCheck::default();
            check.flaw(at, Row::TABLE, id.path(&content), "another");
            loading.row_errors(id, check);
        }
    }
    static REGISTRY: LazyLock<ContentRegistry> = LazyLock::new(|| {
        let mut registry = settled_tables();
        registry
            .judges(LoadStep::Files, |loading: &mut Loading| {
                finds_wrong::<BodyDef>(loading, "");
            })
            .judges(LoadStep::Files, |loading: &mut Loading| {
                finds_wrong::<VfxShaderDef>(loading, "");
            })
            .judges(LoadStep::Files, |loading: &mut Loading| {
                finds_wrong::<ClassDef>(loading, "/xp");
            });
        registry
    });
    let game = one_of_each().shader("still").edit("class", "hero", |hero| {
        hero.as_object_mut().expect("fields").remove("xp");
    });
    let files = game.folder();
    let load = |files: &MemoryFolder, before: Option<&Content>| {
        let before = MadeBefore {
            loaded: before.cloned(),
            held: before.cloned(),
            ids: None,
        };
        let folder = Arc::new(files.clone());
        let purpose = LoadPurpose::Check;
        let off = testkit::off();
        content::load_making(&REGISTRY, folder, "refused", purpose, before, |_| None, off)
            .map_err(|report| report.to_string())
    };
    let before = load(&files, None).expect("the game loads");
    let flaws = before.flaws().iter();
    let wrong: BTreeSet<(&str, bool)> = flaws
        .map(|flaw| {
            (
                flaw.problem.rule,
                flaw.file == default_file(ClassDef::TABLE),
            )
        })
        .collect();
    let every = [
        (BodyDef::TABLE, false),
        (ClassDef::TABLE, true),
        (VfxShaderDef::TABLE, false),
    ];
    assert_eq!(wrong, every.into());

    let after = load(&with_the_emote_renamed(&files), Some(&before));

    assert_eq!(told(&after), told(&Ok(before)));
}

fn with_the_emote_renamed(files: &MemoryFolder) -> MemoryFolder {
    let mut now = files.clone();
    let rules = now.files.get_mut(RULES_FILE).expect("the rules");
    let mut lists: Value = serde_json::from_slice(rules).expect("json");
    lists["emotes"][0]["name"] = json!("Greet");
    *rules = lists.to_string().into_bytes().into();
    now
}

fn emotes(content: &Content) -> Vec<String> {
    let emotes = content.table::<EmoteRow>().rows();
    emotes.map(|emote| emote.name.to_string()).collect()
}

/// The owners in `was` whose scripts `is` holds others of.
fn bound_again(was: &Content, is: &Content) -> Vec<String> {
    let now = is.built::<Scripts>();
    let owners = was.built::<Scripts>().owners();
    let again = owners.filter(|(owner, was)| {
        let is = now.of(**owner);
        was.len() != is.len() || was.iter().zip(is).any(|(was, is)| !Arc::ptr_eq(was, is))
    });
    again.map(|(owner, _)| owner.told(was)).collect()
}

/// A scene is read again only once its own file changed or something it names is otherwise, however
/// large it is and whatever else of its area did or is.
#[test]
fn an_area_that_changed_otherwise_holds_the_scene_it_was_read_with() {
    let (weather, moved) = (path("weather", YARD), path("weather", "elsewhere"));
    let files = one_of_each().folder();
    let area = path("area", YARD);
    let config = fields_file(&area);
    let edited = |files: &MemoryFolder, file: &str, edit: &dyn Fn(&mut Value)| {
        let mut now = files.clone();
        let fields = now.files.get_mut(file).expect("its fields");
        let mut own: Value = serde_json::from_slice(fields).expect("json");
        edit(&mut own);
        *fields = own.to_string().into_bytes().into();
        now
    };
    let called = |name: &str| edited(&files, &config, &|own| own["name"] = json!(name));
    let sword = path("item", "sword");
    let telling = called(&format!("By the <ref>{sword}</ref>"));
    let mut elsewhere = edited(&files, &config, &|own| own["weather"] = json!(moved));
    let fields = elsewhere.files.remove(&fields_file(&weather));
    let fields = fields.expect("the weather");
    elsewhere.files.insert(fields_file(&moved), fields);
    let cases = [
        ("called otherwise", &files, called("Elsewhere")),
        ("its weather renamed", &files, elsewhere),
        (
            "what its name tells of called otherwise",
            &telling,
            edited(&telling, &fields_file(&sword), &|own| {
                own["name"] = json!("Blade")
            }),
        ),
    ];
    for (case, files, now) in cases {
        let before = loaded(files, None).expect(case);
        let was = before.by_path::<AreaDef>(&area).expect(case).get(&before);
        let folder = |files: &MemoryFolder| Arc::new(files.clone());
        let reader = FolderReader::new(registry(), folder(files));
        let held = reader.held().over(&reader, before.clone(), &[]);
        let changed: Vec<String> = (now.files.keys().chain(files.files.keys()))
            .filter(|file| now.files.get(*file) != files.files.get(*file))
            .cloned()
            .collect();

        let Followed { content, left } = followed(&before, (files, &now), true);
        let read = reader.holding(held).reading(folder(&now), &changed);
        let read = read.read::<AreaDef>(&area).expect(case);

        assert!(left.is_empty(), "{case}: {left:?}");
        let is = content.by_path::<AreaDef>(&area).expect(case).get(&content);
        for is in [is, &*read] {
            let reads_as = |area: &AreaDef| (area.name.to_string(), area.weather);
            assert_ne!(reads_as(was), reads_as(is), "{case}");
            assert!(Arc::ptr_eq(&was.scene, &is.scene), "{case}");
        }
    }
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
        let load = loaded(&broken, Some(&InHand::opened(&before)));
        assert!(load.is_err(), "{case}: a load takes it");
        let Followed { content, left } = followed(&before, (&files, &broken), false);
        assert!(left.contains(thing), "{case}: {left:?}");
        let differs = held_otherwise(&before, &content);
        assert!(differs.is_empty(), "{case}: {differs:#?}");
    }
}

/// Whoever judges a game it went on with takes in the ground it worked out since, rather than work it
/// out a second time.
#[test]
fn a_load_takes_in_the_ground_worked_out_since_the_one_before() {
    let size = GroundSize {
        width: 512,
        height: 512,
    };
    let rising = |column: u32, _: u32| Meters(f64::from(column) * 0.01);
    let heights = Heightfield::from_fn(size, HEIGHTS, rising);
    let open = Map::open(size.width as usize, size.height as usize);
    let game = game().engine_rows().whole().area("rise", &open, json!([]));
    let files = game.ground("rise", &heights).folder();
    let tile = files.files.keys().find(|file| is_part(&area::HEIGHT, file));
    let stroke = Edit::Stroke(tile.expect("a tile of heights").clone());
    let stroked = stroke.ways(&files).pop().expect("a stroke");
    let first = TileKey {
        level: 0,
        column: 0,
        row: 0,
    };
    let under = Rect::new(first.whole_rect().min(), Size::zero());
    let heights = |content: &Content| {
        let rise = content.by_path::<AreaDef>(&path("area", "rise"));
        let stands = area::loaded(content, rise.expect("the area"));
        stands.expect("it stands").heights.clone()
    };
    let opened = loaded(&files, None).expect("the game loads");
    let held = followed(&opened, (&files, &stroked), false).content;
    heights(&held).warm(under);
    let in_hand = InHand::edited(&opened, &held);
    let judged = loaded(&stroked, Some(&in_hand)).expect("the game loads");
    assert!(
        heights(&judged).is_warm(under),
        "the ground under the stroke is to be worked out again"
    );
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

/// Whatever is taken out of the game, a thing or a file of one, all is as it was once that is taken back:
/// what named it, and whatever couldn't stand without it. Where a load has something stand in for that, the
/// game is held as that load has it until then, as an editor holds it.
#[test]
fn a_deletion_taken_back_leaves_the_game_as_it_was() {
    let files = one_of_each().folder();
    let opened = loaded(&files, None).expect("the game loads");
    let edits = edits_of(&files).into_iter();
    let deletions = edits.filter(|edit| matches!(edit, Edit::Delete(_)));
    let wrong = at_once(deletions.collect(), |edit| {
        let gone = edit.ways(&files).swap_remove(0);
        let without = match loaded(&gone, Some(&InHand::opened(&opened))) {
            Ok(load) if load.stands_in() => load,
            _ => followed(&opened, (&files, &gone), false).content,
        };
        let back = followed(&without, (&gone, &files), true);
        let left = back.left.iter();
        let left = left.map(|thing| format!("{thing} stands as it did"));
        let told = held_otherwise(&opened, &back.content)
            .into_iter()
            .chain(left);
        told.map(|what| format!("{edit:?}: {what}"))
            .collect::<Vec<_>>()
    });
    let wrong: Vec<String> = wrong.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What a thing is called and what it is laid over are what the files say of it, whatever the game was
/// before: a memory is called by what the thing its name tells of is called now, and a thing is based on
/// nothing once the file that said so is gone.
#[test]
fn what_the_files_say_of_a_thing_holds_whatever_the_game_was_before() {
    let mut files = one_of_each()
        .item("tooth", json!({ "name": "Tooth", "category": "material" }))
        .row(
            "memories",
            "got",
            json!({ "name": format!("Got <ref>{}</ref>", path("item", "tooth")), "forgets": "never" }),
        )
        .folder();
    let is_model = |file: &&String| file.ends_with(".prop.glb");
    let model = files.files.keys().find(is_model).expect("a prop").clone();
    let (base, kin) = (thing_of(&model).expect("a prop"), path("prop", "kin"));
    let bytes = files.files[&model].clone();
    files.files.insert(format!("{kin}.glb"), bytes);
    let write = |files: &mut MemoryFolder, file: &str, fields: Value| {
        let bytes = fields.to_string().into_bytes();
        files.files.insert(file.to_owned(), bytes.into());
    };
    write(&mut files, &fields_file(&kin), json!({ "based_on": base }));
    let before = loaded(&files, None).expect("the game loads");

    let mut now = files.clone();
    let tooth = fields_file(&path("item", "tooth"));
    let mut fields: Value = serde_json::from_slice(&now.files[&tooth]).expect("json");
    fields["name"] = json!("Fang");
    write(&mut now, &tooth, fields);
    now.files.remove(&fields_file(&kin));

    let said = |content: &Content| {
        let memories = content.table::<MemoryDef>().rows();
        let called = memories.map(|memory| memory.name.to_string());
        let props = content.table::<PropDef>();
        let kin = props.id_of(&kin).expect("the kin");
        let based_on = props
            .based_on(kin)
            .map(|base| base.path(content).to_owned());
        (called.collect::<Vec<_>>(), based_on)
    };
    assert_eq!(said(&before).1.as_deref(), Some(&*base));
    let anew = said(&loaded(&now, None).expect("it loads"));
    assert!(anew.0.contains(&"Got Fang".to_owned()), "{anew:?}");
    assert_eq!(anew.1, None);
    let judged = loaded(&now, Some(&InHand::opened(&before))).expect("it loads");
    assert_eq!(said(&judged), anew, "judged");
    let again = loaded(&now, Some(&InHand::opened(&judged))).expect("it loads");
    assert_eq!(said(&again), anew, "judged once more");
    let Followed { content, left } = followed(&before, (&files, &now), false);
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(said(&content), anew, "followed");
}

/// How many edits of each type a load takes.
const EDITS: usize = 3;

/// The seed of the walks every run goes, beside those no run went before.
pub const KNOWN_SEED: u64 = 3_613_176_537_125_108_194;

/// What `opened`, the game of `files`, holds otherwise than as loaded after edits of the type
/// `table`, and of any, picked from `edits`.
fn walk(
    (opened, mut files): (&Content, MemoryFolder),
    (table, edits): (&str, &[Edit]),
    mut rng: Rng,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut in_hand = InHand::opened(opened);
    let of_it = edits
        .iter()
        .filter(|edit| edit.table().as_deref() == Some(table));
    let mut of_it: Vec<&Edit> = of_it.collect();
    let first = of_it.iter().position(|edit| matches!(edit, Edit::Copy(_)));
    let mut first = first.map(|copy| of_it.swap_remove(copy));
    let mut taken = 0;
    while taken < EDITS && (first.is_some() || !of_it.is_empty()) {
        let (edit, any) = match first.take() {
            Some(copy) => (copy, false),
            None if rng.rand_range(0..2) == 0 => (rng.choose(edits).expect("edits"), true),
            None => {
                let at = rng.rand_range(0..of_it.len() as u32) as usize;
                (of_it.swap_remove(at), false)
            }
        };
        let ways = edit.ways(&files).into_iter();
        let made = ways.map(|way| {
            let load = during(edit, || judged(&way, &in_hand, edit, &mut wrong));
            (load, way)
        });
        let mut made: Vec<_> = made.collect();
        let Some(taken_at) = made.iter().position(|(load, _)| load.is_ok()) else {
            if let Some((_, refused)) = made.last() {
                during(edit, || {
                    let followed = followed(&in_hand.held, (&files, refused), false);
                    followed.content.told(registry());
                });
            }
            continue;
        };
        let (Ok(load), now) = made.swap_remove(taken_at) else {
            continue;
        };
        taken += usize::from(!any);
        in_hand = follow((in_hand, &files), (load, &now), (edit, false), &mut wrong);
        if rng.rand_range(0..4) == 0 {
            let load = during(edit, || judged(&files, &in_hand, edit, &mut wrong));
            let load = load.expect("it loaded before");
            in_hand = follow((in_hand, &now), (load, &files), (edit, true), &mut wrong);
        } else {
            files = now;
        }
    }
    assert!(taken > 0, "a load takes no edit of the type {table}");
    wrong
}

/// The game `in_hand`, made of the files `was`, brought to `files` as an editor does, `load` being what
/// a load makes of those: notes in `wrong` what it holds otherwise, and goes on from the load then.
fn follow(
    (in_hand, was): (InHand, &MemoryFolder),
    (load, files): (Content, &MemoryFolder),
    (edit, taken_back): (&Edit, bool),
    wrong: &mut Vec<String>,
) -> InHand {
    let edit = format!("{edit:?}{}", if taken_back { " taken back" } else { "" });
    let followed = during(&edit, || followed(&in_hand.held, (was, files), taken_back));
    // What stands in for a thing that lacks a value, and whether it still lacks it, can rest on what a
    // load alone holds the game to: whoever follows the files takes it from the load.
    if load.stands_in() || followed.content.stands_in() {
        return in_hand.with(&load, &load);
    }
    let left = followed
        .left
        .iter()
        .map(|thing| format!("{edit}: {thing} stands as it did"));
    let differs = during(&edit, || held_otherwise(&load, &followed.content));
    let differs: Vec<String> = left
        .chain(differs.iter().map(|what| format!("{edit}: {what}")))
        .collect();
    let held = if differs.is_empty() {
        &followed.content
    } else {
        &load
    };
    wrong.extend(differs);
    in_hand.with(&load, held)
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
    let Followed { content, left } =
        reader.following(content, &changed, read, |_| None, testkit::off());
    Followed {
        content: all_standing(&content),
        left,
    }
}

/// A game whoever works on it has in hand.
pub struct InHand {
    /// As it loaded when it last lacked nothing.
    whole: Content,
    /// As it loaded last.
    loaded: Content,
    /// As it has followed its files since.
    held: Content,
    /// What its things go by, where they keep to it.
    ids: Option<ContentScope>,
}

impl InHand {
    pub fn opened(content: &Content) -> InHand {
        InHand {
            whole: content.clone(),
            loaded: content.clone(),
            held: content.clone(),
            ids: None,
        }
    }

    /// A game that lacks nothing and was judged last as `loaded`, as an editor has it: its things go by
    /// what they do in what it `held` since.
    pub fn edited(loaded: &Content, held: &Content) -> InHand {
        InHand {
            whole: loaded.clone(),
            loaded: loaded.clone(),
            held: held.clone(),
            ids: Some(ContentScope::of(held).paths_only()),
        }
    }

    fn with(self, loaded: &Content, held: &Content) -> InHand {
        let lacks_nothing = loaded.gaps().is_empty() && loaded.flaws().is_empty();
        InHand {
            whole: if lacks_nothing {
                loaded.clone()
            } else {
                self.whole
            },
            loaded: loaded.clone(),
            held: held.clone(),
            ids: self.ids,
        }
    }
}

/// The files of a game, those vouched for that are as they were when it was last whole.
struct VouchedFolder {
    files: MemoryFolder,
    whole: Content,
}

impl ContentFolder for VouchedFolder {
    fn name(&self) -> String {
        self.files.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        self.files.entries(dir)
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        self.files.read(file)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.files.version(file)
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        let was = self.whole.built::<FileHashes>().0.get(file)?;
        let now = FileHash::of(self.files.files.get(file)?);
        (now == *was).then_some(now)
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        self.whole.built::<BundlePartLists>().0.get(bundle) == Some(parts)
    }
}

/// The game `files` hold as a load has it for whoever has it `in_hand` as it was before `edit`: notes in
/// `wrong` what one that knows nothing of it answers, tells or reads otherwise.
fn judged(
    files: &MemoryFolder,
    in_hand: &InHand,
    edit: &Edit,
    wrong: &mut Vec<String>,
) -> Result<Content, String> {
    let load = loaded(files, Some(in_hand));
    let anew = loaded(files, None);
    let [told_here, told_anew] = [&load, &anew].map(told);
    if told_here != told_anew {
        wrong.push(format!(
            "{edit:?}: {told_here:#?}, and opened anew {told_anew:#?}"
        ));
    }
    if let (Ok(load), Ok(anew)) = (&load, &anew) {
        let differs = held_otherwise(anew, load.as_files_hold());
        wrong.extend(
            differs
                .iter()
                .map(|what| format!("{edit:?} judged: {what}")),
        );
    }
    load
}

/// All that `load` tells of a game: why it refuses it, or what the game lacks, has wrong and is
/// warned of.
fn told(load: &Result<Content, String>) -> Result<[Vec<String>; 3], String> {
    let content = load.as_ref().map_err(String::clone)?;
    let warned = content.as_files_hold().built::<LoadWarnings>().0.as_slice();
    Ok([content.gaps(), content.flaws(), warned].map(|errors| {
        let mut told: Vec<String> = errors.iter().map(LoadError::to_string).collect();
        told.sort();
        told
    }))
}

/// The game `files` hold as a load has it for whoever has it `in_hand` as it was, or knows nothing of it.
pub fn loaded(files: &MemoryFolder, in_hand: Option<&InHand>) -> Result<Content, String> {
    let files = files.clone();
    let folder: Arc<dyn ContentFolder> = match in_hand {
        Some(InHand { whole, .. }) => Arc::new(VouchedFolder {
            files,
            whole: whole.clone(),
        }),
        None => Arc::new(files),
    };
    let before = MadeBefore {
        loaded: in_hand.map(|in_hand| in_hand.loaded.clone()),
        held: in_hand.map(|in_hand| in_hand.held.clone()),
        ids: in_hand.and_then(|in_hand| in_hand.ids.clone()),
    };
    load_to(LoadPurpose::Check, folder, before)
}

/// The game `files` hold as an editor opens it, held to no rule that takes long, and as it is first judged
/// then.
pub fn opened_and_judged(files: &MemoryFolder) -> Result<[Content; 2], String> {
    let folder = Arc::new(files.clone());
    let opened = load_to(LoadPurpose::Play, folder.clone(), MadeBefore::default())?;
    let before = MadeBefore {
        loaded: Some(opened.clone()),
        held: Some(opened.clone()),
        ids: Some(ContentScope::of(&opened).paths_only()),
    };
    let judged = load_to(LoadPurpose::Check, folder, before)?;
    Ok([opened, judged])
}

fn load_to(
    purpose: LoadPurpose,
    folder: Arc<dyn ContentFolder>,
    before: MadeBefore,
) -> Result<Content, String> {
    load_making(
        folder,
        "it did not load",
        purpose,
        before,
        |_| None,
        testkit::off(),
    )
    .map_err(|report| report.to_string())
}

#[derive(Clone, Debug)]
pub enum Edit {
    /// The value at a place of a file, made another.
    Change(String, String),
    TakeOut(String, String),
    /// An entry of a list, put first.
    PutFirst(String, String),
    /// A thing or a file of media, with its files, or one file of a thing.
    Delete(String),
    Copy(String),
    Rename(String),
    /// A picture, made another.
    Repaint(String),
    /// A tile of an area's ground, values far apart on it made others it holds, as a stroke lays them.
    Stroke(String),
    /// A tile of an area's ground, values far apart on it made a number the area has nothing listed
    /// under, with what is listed there from then on.
    ListAnother(String),
}

pub fn edits_of(folder: &MemoryFolder) -> Vec<Edit> {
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
        if AreaDef::STREAMED.iter().any(|part| is_part(part, file)) {
            edits.push(Edit::Stroke(file.clone()));
        }
        if listed_by(file).is_some() {
            edits.push(Edit::ListAnother(file.clone()));
        }
        let thing = thing_of(file);
        if thing
            .as_ref()
            .is_none_or(|thing| thing != file && fields_file(thing) != *file)
        {
            edits.push(Edit::Delete(file.clone()));
        }
        things.extend(thing);
    }
    for thing in things {
        edits.push(Edit::Delete(thing.clone()));
        edits.push(Edit::Copy(thing.clone()));
        edits.push(Edit::Rename(thing));
    }
    edits
}

/// Whether `file` is the part `part` of an area's bundle.
pub fn is_part(part: &PartSpec, file: &str) -> bool {
    let within = file.split_once(&format!(".{}/", AreaDef::TABLE));
    within.is_some_and(|(_, file)| part.matches(file))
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
    pub fn table(&self) -> Option<String> {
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
                table_of(&thing_of(thing).unwrap_or(thing.clone())).map(str::to_owned)
            }
            Edit::Repaint(_) => None,
            Edit::Stroke(_) | Edit::ListAnother(_) => Some(AreaDef::TABLE.to_owned()),
        }
    }

    /// The files after the edit, in each way it may be made of `folder` as it stands: none where
    /// what it is of is gone.
    pub fn ways(&self, folder: &MemoryFolder) -> Vec<MemoryFolder> {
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
            Edit::Stroke(file) => {
                let tile = folder.files.get(file);
                let stroked = tile.and_then(|tile| stroked(tile, None));
                Vec::from_iter(stroked.map(|tile| {
                    made(&|files| {
                        files.insert(file.clone(), tile.clone().into());
                    })
                }))
            }
            Edit::ListAnother(file) => {
                let edited = another_listed(folder, file);
                Vec::from_iter(edited.map(|edited| made(&|files| files.extend(edited.clone()))))
            }
        }
    }
}

/// The list the numbers in `file`, a tile of an area's ground, are of, and the type of what it lists.
fn listed_by(file: &str) -> Option<(&'static str, &'static str)> {
    if is_part(&area::PAINT, file) {
        Some(("terrains", TerrainDef::TABLE))
    } else if is_part(&area::LIQUID_MAP, file) {
        Some(("liquids", LiquidDef::TABLE))
    } else {
        None
    }
}

/// `file`, a tile of an area's ground, with some of its values made a number the area has nothing listed
/// under, and the area's own with what goes by it listed.
fn another_listed(folder: &MemoryFolder, file: &str) -> Option<[(String, Arc<[u8]>); 2]> {
    let (list, table) = listed_by(file)?;
    let area = fields_file(&thing_of(file)?);
    let mut fields: Value = serde_json::from_slice(folder.files.get(&area)?).ok()?;
    let listed = fields.get(list).and_then(Value::as_object).cloned();
    let listed = listed.unwrap_or_default();
    let mut things = (folder.files.keys())
        .filter(|file| table_of(file) == Some(table) && default_file(table) != **file);
    let another = things.find(|thing| listed.values().all(|listed| listed != thing.as_str()))?;
    let number = (0..u8::MAX).find(|number| !listed.contains_key(&number.to_string()))?;
    fields[list][number.to_string()] = json!(another);
    let tile = stroked(folder.files.get(file)?, Some(number))?;
    Some([
        (area, fields.to_string().into_bytes().into()),
        (file.to_owned(), tile.into()),
    ])
}

/// `tile` as a stroke that lands on it here and there leaves it: with its first inner value, the last of
/// its upper quarter, and where it has any the first that differs from the one before it, made `number`, or
/// the other of those two. Its edge stays, which meets the tiles beside it.
fn stroked(tile: &[u8], number: Option<u8>) -> Option<Vec<u8>> {
    let mut reader = png::Decoder::new(io::Cursor::new(tile)).read_info().ok()?;
    let mut values = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut values).ok()?;
    let size = info.color_type.samples() * info.bit_depth as usize / 8;
    let (wide, high) = (info.width as usize, info.height as usize);
    let inner = (1..high - 1).flat_map(|row| (2..wide - 1).map(move |column| row * wide + column));
    let mut dabs = vec![wide + 2, (high / 4).max(3) * wide - wide - 3];
    let other = |values: &[u8], at: usize| {
        let (was, now) = (
            &values[(at - 1) * size..at * size],
            &values[at * size..][..size],
        );
        (was != now).then(|| [was.to_vec(), now.to_vec()])
    };
    let laid = match number {
        Some(number) => [vec![number; size], vec![number; size]],
        None => {
            let mut differing = inner.filter_map(|at| Some((at, other(&values, at)?)));
            let (at, laid) = differing.next()?;
            dabs.push(at);
            laid
        }
    };
    for at in dabs {
        let value = &mut values[at * size..][..size];
        let dab = if *value == laid[0] {
            &laid[1]
        } else {
            &laid[0]
        };
        value.copy_from_slice(dab);
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, info.width, info.height);
    encoder.set_color(info.color_type);
    encoder.set_depth(info.bit_depth);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&values).ok()?;
    writer.finish().ok()?;
    Some(bytes)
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
pub fn stem(thing: &str) -> &str {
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
pub fn is_of(thing: &str, file: &str) -> bool {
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

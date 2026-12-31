//! Content brought along with its files holds what a load of them does, whatever was changed: what
//! a view draws from the frame an edit is made on is what the load that judges it comes to.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::{Arc, LazyLock};

use engine::core::content::bundle::{Bundle, PartSpec};
use engine::core::content::files::table_of;
use engine::core::content::{
    self, BundlePartLists, Content, ContentFile, ContentFolder, ContentRegistry, ContentScope,
    FileHash, FileHashes, FileShape, FileVersion, FolderEntry, FolderReader, Followed, LoadError,
    LoadPurpose, LoadReport, LoadStep, LoadWarnings, Loading, MadeBefore, MemoryFolder, RULES_FILE,
    RowCheck, SETTINGS_FILE, default_file, fields_file,
};
use engine::core::script::Scripts;
use engine::core::vfx::VfxShaderDef;
use engine::systems::actor::BodyDef;
use engine::systems::actor::model::ActorModel;
use engine::systems::actor::pieces::Pieces;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{self, AreaDef, AreaId, TerrainDef};
use engine::systems::class::ClassDef;
use engine::systems::emote::EmoteRow;
use engine::systems::liquid::LiquidDef;
use engine::systems::memory::MemoryDef;
use engine::systems::{load_making, registry, settled_tables};
use serde_json::{Value, json};
use testkit::{
    Game, Map, YARD, all_standing, at_once, during, held_otherwise, one_of_each, path, png,
};

/// Every thing of a game that has one of each type is edited by itself: each value it states made another
/// at once, but those a load refuses; and one of each type called something else and copied, since a load
/// numbers those after it anew. What a load that knows the game before makes of the edit, and what
/// whoever follows the files holds with no load at all, is what one that knows nothing of it comes to;
/// and with the edit taken back all is as it was.
#[test]
fn content_that_follows_its_files_holds_what_a_load_of_them_does() {
    let files = with_a_painted_meadow().folder();
    let opened = loaded(&files, None).expect("the game loads");
    let told = opened.told(registry()).into_iter();
    let empty = told.filter(|(_, told)| told.pieces.is_empty());
    let empty: Vec<&str> = empty.map(|(name, _)| name).collect();
    assert!(empty.is_empty(), "the game holds none of {empty:?}");
    let told = at_once(edits_of(&files), |edit| {
        let told = during(edit, || follows_and_goes_back((&opened, &files), edit));
        (edit.kind(), told)
    });
    let taken = |(kind, told): &(String, Option<_>)| told.is_some().then(|| kind.clone());
    let taken: BTreeSet<String> = told.iter().filter_map(taken).collect();
    let kinds: BTreeSet<String> = told.iter().map(|(kind, _)| kind.clone()).collect();
    let never: Vec<&str> = kinds.difference(&taken).map(String::as_str).collect();
    assert_eq!(never, NEVER_TAKEN);
    let wrong: Vec<String> = told
        .into_iter()
        .filter_map(|(_, told)| told)
        .flatten()
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What no load takes: a game has one catalog of messages, no word is in two lists of memories, and a
/// voice's recordings go by its letters.
const NEVER_TAKEN: [&str; 5] = [
    "copy memory_list",
    "copy messages",
    "copy wav",
    "rename messages",
    "rename wav",
];

/// An edit works out again what rests on what it changed, and nothing else: the areas, the bodies and
/// the scripts of a game stand on as they were when an emote is called something else, and an area does
/// when the ground of another is painted.
#[test]
fn what_rests_on_nothing_an_edit_changed_is_not_worked_out_again() {
    let files = with_a_painted_meadow().folder();
    let before = loaded(&files, None).expect("the game loads");
    let stands = |after: &Content, area: AreaId| {
        let [was, is] = [&before, after].map(|content| area::shared(content, area));
        Arc::ptr_eq(was, is)
    };
    let now = with_the_emote_renamed(&files);
    let after = followed(&before, (&files, &now), true).content;

    assert_ne!(emotes(&before), emotes(&after));
    for area in before.ids::<AreaDef>() {
        assert!(stands(&after, area), "{}", area.path(&before));
    }
    for body in before.ids::<BodyDef>() {
        let [was, is] = [&before, &after].map(|content| ActorModel::get(content, body));
        assert!(std::ptr::eq(was, is), "{}", body.path(&before));
    }
    assert_eq!(bound_again(&before, &after), Vec::<String>::new());

    let [yard, meadow] = [YARD, "meadow"].map(|area| {
        let area = before.by_path::<AreaDef>(&path("area", area));
        area.expect("the area")
    });
    let mut painted = files
        .files
        .keys()
        .filter(|file| is_part(&area::PAINT, file) && file.starts_with(meadow.path(&before)));
    let tile = painted.next().cloned().expect("its paint");
    let stroke = Edit::ListAnother(tile);
    let (now, _) = (stroke.taken(&files, |now| load(now, None))).expect("a load takes it");
    let after = followed(&before, (&files, &now), true).content;
    assert!(!stands(&after, meadow));
    assert!(stands(&after, yard));
}

fn with_a_painted_meadow() -> Game {
    let row = "#....".repeat(8);
    let rocky = Map::of(&[row.as_str(); 40]);
    one_of_each().area("meadow", &rocky, json!([]))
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

/// Something can rest on what a row says without naming the row: a body stands as in a stance it has
/// in each that is made of one, and a script completes whichever area's task. An edit there that says
/// as much as before reaches it still.
#[test]
fn an_edit_reaches_what_rests_on_a_row_it_does_not_name() {
    let stood = |parts: [&str; 2]| {
        one_of_each()
            .stance("lamp", "off_hand")
            .stance("sling", "main_hand")
            .stance_of("lamp_and_other", parts)
            .edit("body", "hero", |hero| {
                hero["stances"] = json!({ "lamp": { "talk": "talk" } });
            })
    };
    let asked = |task: &str| {
        let completes = json!({ "nodes": {
            "when_used": { "when_used": {}, "to": { "next": "complete" } },
            "complete": { "finish_task": { "task": "look" } },
        } });
        one_of_each()
            .area("vault", &Map::open(8, 8), json!([]))
            .edit("area", "vault", |vault| {
                vault["private"] = json!({
                    "players": [1, 2],
                    "price": [{ "item": path("item", "lens") }],
                    "says": { "empty": "Nothing.", "wrong": "{items}?", "right": "That." },
                    "cooldown": 1.0,
                    "empties_after": 1.0,
                    "closes_after": 1.0,
                    "goals": [{ "task": { "task": task, "label": "Look" } }],
                });
            })
            .item(
                "lens",
                json!({ "category": "material", "script": completes }),
            )
    };
    let timed = |name: &str| {
        let waits = json!({ "nodes": {
            "when_used": { "when_used": {}, "to": { "next": "if" } },
            "if": { "if": { "holds": { "type": "during", "time": "Dusk" } } },
        } });
        one_of_each()
            .edit_settings(|settings| {
                let times = settings["daylight"]["times"].as_array_mut().expect("times");
                times[0]["name"] = json!(name);
            })
            .item("lens", json!({ "category": "material", "script": waits }))
    };
    let plays = |name: &str| {
        let bows = json!({ "nodes": {
            "when_used": { "when_used": {}, "to": { "next": "bow" } },
            "bow": { "animate": { "move": "bow" } },
        } });
        one_of_each()
            .plays("hero", json!({ name: "attack" }))
            .item("lens", json!({ "category": "material", "script": bows }))
    };
    let cases = [
        (
            "a stance is made of others",
            stood(["gear", "sling"]),
            stood(["lamp", "sling"]),
        ),
        ("a task is another", asked("look"), asked("leave")),
        ("nobody plays it", plays("bow"), plays("nod")),
        ("a time of day is another", timed("Dusk"), timed("Dawn")),
    ];
    for (case, was, now) in cases {
        let [was, now] = [was, now].map(|game: Game| game.folder());
        let before = loaded(&was, None).expect(case);
        let anew = loaded(&now, None);
        let judged = loaded(&now, Some(&InHand::opened(&before)));
        assert_eq!(told(&judged), told(&anew), "{case}");
        let Ok(anew) = anew else {
            continue;
        };
        assert!(!held_otherwise(&before, &anew).is_empty(), "{case}");
        let Followed { content, .. } = followed(&before, (&was, &now), true);
        for held in [&content, judged.as_ref().expect(case).as_files_hold()] {
            let differs = held_otherwise(&anew, held);
            assert!(differs.is_empty(), "{case}: {differs:#?}");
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
    let things = files.files.keys().filter_map(|file| thing_of(file));
    let of_a_thing = |file: &&String| thing_of(file).is_some_and(|of| fields_file(&of) == **file);
    let others = files.files.keys().filter(|file| !of_a_thing(file)).cloned();
    let deleted: BTreeSet<String> = things.chain(others).collect();
    let wrong = at_once(deleted.into_iter().collect(), |deleted| {
        let mut gone = files.clone();
        gone.files.retain(|file, _| !is_of(deleted, file));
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
        told.map(|what| format!("{deleted}: {what}"))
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

/// What the game `opened`, of `files`, comes to hold otherwise than a load that knows nothing of it does,
/// with `edit` made and taken back.
fn follows_and_goes_back(
    (opened, files): (&Content, &MemoryFolder),
    edit: &Edit,
) -> Option<Vec<String>> {
    let in_hand = InHand::opened(opened);
    let (now, judged) = edit.taken(files, |now| load(now, Some(&in_hand)))?;
    let anew = loaded(&now, None);
    let mut wrong = Vec::new();
    let [told_here, told_anew] = [&Ok(judged.clone()), &anew].map(told);
    if told_here != told_anew {
        wrong.push(format!("{told_here:#?}, and opened anew {told_anew:#?}"));
    }
    let Ok(anew) = anew else {
        return Some(wrong);
    };
    let differs = held_otherwise(&anew, judged.as_files_hold()).into_iter();
    let differs = differs.chain(stale(&judged));
    wrong.extend(differs.map(|what| format!("judged: {what}")));
    let following = followed(opened, (files, &now), false);
    // What stands in for a thing that lacks a value, and whether it still lacks it, can rest on what a
    // load alone holds the game to: whoever follows the files takes it from the load.
    let holds = if judged.stands_in() || following.content.stands_in() {
        judged
    } else {
        let left = following.left.iter();
        wrong.extend(left.map(|thing| format!("{thing} stands as it did")));
        wrong.extend(held_otherwise(&anew, &following.content));
        wrong.extend(stale(&following.content));
        following.content
    };
    let back = followed(&holds, (&now, files), true);
    let left = (back.left.iter()).map(|thing| format!("{thing} stands as it did"));
    let differs = left.chain(held_otherwise(opened, &back.content));
    wrong.extend(differs.map(|what| format!("taken back: {what}")));
    let wrong = wrong.iter().map(|what| format!("{edit:?}: {what}"));
    Some(wrong.collect())
}

/// What of the areas of `content` would stand otherwise had all of them been made just now.
fn stale(content: &Content) -> Vec<String> {
    let areas = content.ids::<AreaDef>();
    let stale = areas.flat_map(|area| area::stale(content, area, testkit::off()));
    stale
        .map(|kind| format!("{kind} stands as it did"))
        .collect()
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
    load(files, in_hand).map_err(|report| report.to_string())
}

fn load(files: &MemoryFolder, in_hand: Option<&InHand>) -> Result<Content, LoadReport> {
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

fn load_to(
    purpose: LoadPurpose,
    folder: Arc<dyn ContentFolder>,
    before: MadeBefore,
) -> Result<Content, LoadReport> {
    load_making(
        folder,
        "it did not load",
        purpose,
        before,
        |_| None,
        testkit::off(),
    )
}

#[derive(Clone, Debug)]
enum Edit {
    /// Every value a file states, made another.
    Values(String),
    /// The first of some things of one type that a load takes a copy of.
    Copy(Vec<String>),
    /// The first of some things of one type that a load takes called something else.
    Rename(Vec<String>),
    /// A picture, made another.
    Repaint(String),
    /// A tile of an area's ground, values far apart on it made others it holds, as a stroke lays them.
    Stroke(String),
    /// A tile of an area's ground, values far apart on it made a number the area has nothing listed
    /// under, with what is listed there from then on.
    ListAnother(String),
}

fn edits_of(folder: &MemoryFolder) -> Vec<Edit> {
    let mut edits = Vec::new();
    let mut of_type: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (file, bytes) in &folder.files {
        if serde_json::from_slice::<Value>(bytes).is_ok() {
            edits.push(Edit::Values(file.clone()));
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
        if let Some(thing) = thing_of(file)
            && let Some(table) = table_of(&thing)
        {
            let things = of_type.entry(table.to_owned()).or_default();
            if !things.contains(&thing) {
                things.push(thing);
            }
        }
    }
    for things in of_type.into_values() {
        edits.push(Edit::Copy(things.clone()));
        edits.push(Edit::Rename(things));
    }
    edits
}

/// Whether `file` is the part `part` of an area's bundle.
fn is_part(part: &PartSpec, file: &str) -> bool {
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

fn places(value: &Value, at: String, each: &mut impl FnMut(&str)) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let at = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                each(&at);
                places(value, at, each);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                let at = format!("{at}/{index}");
                each(&at);
                places(value, at, each);
            }
        }
        _ => {}
    }
}

/// The files of a game, by path.
type Files = BTreeMap<String, Arc<[u8]>>;

impl Edit {
    /// What sort of edit it is, and of which type of thing.
    fn kind(&self) -> String {
        let (does, to) = match self {
            Edit::Values(file) => ("values", file),
            Edit::Copy(things) => ("copy", &things[0]),
            Edit::Rename(things) => ("rename", &things[0]),
            Edit::Repaint(file) => ("repaint", file),
            Edit::Stroke(file) => ("stroke", file),
            Edit::ListAnother(file) => ("list another", file),
        };
        format!("{does} {}", table_of(to).unwrap_or(to))
    }

    /// `folder` with as much of the edit made as `load` takes, and what it makes of that: nothing where it
    /// takes none of it.
    fn taken(
        &self,
        folder: &MemoryFolder,
        load: impl Fn(&MemoryFolder) -> Result<Content, LoadReport>,
    ) -> Option<(MemoryFolder, Content)> {
        let with = |edited: Files| {
            let mut now = folder.clone();
            now.files.extend(edited);
            now
        };
        let now = match self {
            Edit::Values(file) => return values_taken(folder, file, load),
            Edit::Copy(things) => {
                return first_taken(things, load, |thing| {
                    moved(folder, thing, |files, file, copy| {
                        let bytes = files[file].clone();
                        files.insert(copy, bytes);
                    })
                });
            }
            Edit::Rename(things) => {
                return first_taken(things, load, |thing| renamed(folder, thing));
            }
            Edit::Repaint(file) => Some(with([(file.clone(), png(4, 2).into())].into())),
            Edit::Stroke(file) => {
                let tile = stroked(&folder.files[file], None);
                tile.map(|tile| with([(file.clone(), tile.into())].into()))
            }
            Edit::ListAnother(file) => {
                another_listed(folder, file).map(|edited| with(edited.into()))
            }
        }?;
        let loaded = load(&now).ok()?;
        Some((now, loaded))
    }
}

fn first_taken(
    things: &[String],
    load: impl Fn(&MemoryFolder) -> Result<Content, LoadReport>,
    edited: impl Fn(&str) -> Option<MemoryFolder>,
) -> Option<(MemoryFolder, Content)> {
    things.iter().find_map(|thing| {
        let now = edited(thing)?;
        let loaded = load(&now).ok()?;
        Some((now, loaded))
    })
}

/// `folder` with every value `file` states made the first of what else it may be that `load` takes, or left
/// as it is where that is none, and what it makes of that.
fn values_taken(
    folder: &MemoryFolder,
    file: &str,
    load: impl Fn(&MemoryFolder) -> Result<Content, LoadReport>,
) -> Option<(MemoryFolder, Content)> {
    let fields: Value = serde_json::from_slice(&folder.files[file]).ok()?;
    let mut to_try: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    places(&fields, String::new(), &mut |pointer| {
        let value = fields.pointer(pointer).expect("a value");
        let mut others = others(value, folder);
        others.reverse();
        if !others.is_empty() {
            to_try.insert(pointer.to_owned(), others);
        }
    });
    let with = |made: &[(&String, &Vec<Value>)]| {
        let mut edited = fields.clone();
        for (pointer, others) in made {
            *edited.pointer_mut(pointer)? = others.last()?.clone();
        }
        let mut now = folder.clone();
        let bytes = edited.to_string().into_bytes();
        now.files.insert(file.to_owned(), bytes.into());
        Some(now)
    };
    while !to_try.is_empty() {
        let now = with(&Vec::from_iter(&to_try))?;
        let refused = match load(&now) {
            Ok(loaded) => return Some((now, loaded)),
            Err(refused) => refused,
        };
        let refused: Vec<String> = (refused.errors.iter())
            .filter(|error| error.file == file)
            .map(|error| error.at.pointer().to_owned())
            .collect();
        let is_refused = |pointer: &str| {
            let within = |a: &str, b: &str| {
                a == b || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
            };
            refused
                .iter()
                .any(|at| within(at, pointer) || within(pointer, at))
        };
        let mut told = false;
        for (_, others) in to_try.iter_mut().filter(|(at, _)| is_refused(at)) {
            others.pop();
            told = true;
        }
        // What another file is refused for tells of none of them, so each is tried by itself.
        if !told {
            for (pointer, others) in &mut to_try {
                if load(&with(&[(pointer, others)])?).is_err() {
                    others.pop();
                    told = true;
                }
            }
        }
        if !told {
            to_try.pop_last();
        }
        to_try.retain(|_, others| !others.is_empty());
    }
    None
}

fn renamed(folder: &MemoryFolder, thing: &str) -> Option<MemoryFolder> {
    let mut now = moved(folder, thing, |files, file, renamed| {
        let bytes = files.remove(file).expect("a file of it");
        files.insert(renamed, bytes);
    })?;
    for bytes in now.files.values_mut() {
        if let Ok(text) = std::str::from_utf8(bytes)
            && text.contains(thing)
        {
            *bytes = text.replace(thing, &renamed_to(thing)).into_bytes().into();
        }
    }
    Some(now)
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

/// What else `was` may be: a load tells which of them it takes.
fn others(was: &Value, folder: &MemoryFolder) -> Vec<Value> {
    match was {
        Value::Bool(was) => vec![json!(!was)],
        Value::Number(was) if was.is_i64() || was.is_u64() => {
            let was = was.as_i64().expect("an integer");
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

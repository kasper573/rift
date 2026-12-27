use std::collections::HashSet;
use std::future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::gltf::{Gltf, GltfMaterial, GltfPlugin};
use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats};
use bevy::prelude::*;
use bevy::tasks::futures_lite::future::block_on;
use bevy::world_serialization::WorldSerializationPlugin;
use engine::core::assets::loader::PngLoader;
use engine::core::assets::{self, SyncedAssetReader};
use engine::core::content::asset::AssetKind;
use engine::core::content::store::ContentStore;
use engine::core::content::sync::{
    AssetCopies, ContentSource, FILES, MANIFEST, ServedContent, SyncError, SyncPolicy, SyncStatus,
    SyncedAssets, SyncedContent, is_content_of, sync,
};
use engine::core::content::version;
use engine::core::content::{FileHash, FileHashes, LoadPurpose, load};
use engine::core::os::FetchFailure;
use engine::core::time::Backoff;
use engine::core::units::Seconds;
use engine::core::work::{Work, WorkPlugin};
use engine::systems::messages::{self, Messages};
use futures_util::future::BoxFuture;
use serde_json::json;
use testkit::{Game, Map, glb_naming_image, png, wav};

use crate::store::TestStore;
use crate::support::game;

/// The assets are read from the store as they are asked for, so one the store loses after the
/// sync is fetched again as it is next read, and kept.
#[test]
fn a_first_visit_fetches_everything_content_names_keeping_only_it_and_a_later_visit_only_the_manifest()
 {
    let server = FakeServer::new(served(
        sounding()
            .file("downloads/Unused Clip.glb", testkit::glb(&[]))
            .file("downloads/manual.pdf", "a manual"),
    ));
    let store = TestStore::default();
    let stale = "0".repeat(64);
    store.put(&stale, b"left over from another game");

    let synced = run(&server, &store).expect("the first visit syncs");

    let every_file = expected_hashes(&server.served.lock().unwrap(), &synced);
    let requested: HashSet<String> = server.requested_hashes().into_iter().collect();
    assert_eq!(requested, every_file);
    assert_eq!(synced.assets.len(), assets_of(&synced));
    let fetched: HashSet<&str> = synced.files.iter().map(|file| file.path.as_str()).collect();
    assert!(fetched.contains(slash_clip().as_str()), "{fetched:?}");
    assert!(
        fetched.contains("starter/default.sound.json"),
        "what the game's files start from comes with them: {fetched:?}"
    );
    assert!(
        fetched.iter().all(|path| !path.starts_with("downloads/")),
        "media nothing names is never fetched: {fetched:?}"
    );
    assert!(!synced.rows.is_empty());
    assert!(!synced.memory_only);
    let kept: HashSet<String> = store.hashes().into_iter().collect();
    assert_eq!(kept, every_file);

    server.forget_requests();
    let again = run(&server, &store).expect("the next visit syncs");
    assert_eq!(server.requests.lock().unwrap().as_slice(), [MANIFEST]);
    assert!(again.manifest.same_content(&synced.manifest));
    assert_eq!(again.assets.len(), synced.assets.len());

    let file = again
        .files
        .iter()
        .find(|file| !file.is_row())
        .expect("an asset");
    let bytes = block_on(again.assets.read(&file.path)).expect("the asset reads");
    store.drop_entry(&file.held.hash);
    server.forget_requests();
    assert_eq!(
        block_on(again.assets.read(&file.path)).as_deref(),
        Some(&bytes[..]),
        "lost from the store, fetched again"
    );
    assert_eq!(
        server.requested_hashes(),
        std::slice::from_ref(&file.held.hash)
    );
    assert!(store.hashes().contains(&file.held.hash), "and kept");
}

#[test]
fn a_store_lacking_files_or_holding_rotten_ones_is_made_whole_by_fetching_exactly_those() {
    {
        let server = FakeServer::new(served(sounding()));
        let complete = TestStore::default();
        run(&server, &complete).expect("a full sync");
        let every_file = complete.hashes();
        let (kept, lacked) = every_file.split_at(every_file.len() / 2);
        let partial = TestStore::default();
        for hash in kept {
            let bytes = complete.read(hash).expect("a kept file");
            partial.put(hash, &bytes);
        }
        server.forget_requests();

        run(&server, &partial).expect("the sync resumes");

        let requested: HashSet<String> = server.requested_hashes().into_iter().collect();
        let lacked: HashSet<String> = lacked.iter().cloned().collect();
        assert_eq!(requested, lacked);
        assert_eq!(partial.hashes(), every_file);
    }
    {
        let server = FakeServer::new(served(sounding()));
        let store = TestStore::default();
        let first = run(&server, &store).expect("a full sync");
        let file = first
            .files
            .iter()
            .find(|file| file.path == slash_clip())
            .expect("the sound is indexed")
            .clone();

        server
            .corrupt_once
            .lock()
            .unwrap()
            .insert(file.held.hash.clone());
        let fresh = TestStore::default();
        server.forget_requests();
        let synced = run(&server, &fresh).expect("a corrupt download is retried");
        let fetched_twice = server
            .requested_hashes()
            .iter()
            .filter(|hash| **hash == file.held.hash)
            .count();
        assert_eq!(fetched_twice, 2);
        assert_eq!(
            blake3::hash(&block_on(synced.assets.read(&file.path)).expect("the asset reads"))
                .to_hex()
                .as_str(),
            file.held.hash
        );

        store.put(&file.held.hash, b"rotten on the device");
        server.forget_requests();
        let synced = run(&server, &store).expect("a store holding a rotten file syncs");
        assert_eq!(
            blake3::hash(&block_on(synced.assets.read(&file.path)).expect("the asset reads"))
                .to_hex()
                .as_str(),
            file.held.hash
        );
        assert_eq!(
            server.requested_hashes(),
            std::slice::from_ref(&file.held.hash),
            "the rotten file fetched again as it is read"
        );
        let repaired = store.read(&file.held.hash).expect("stored again");
        assert_eq!(blake3::hash(&repaired).to_hex().as_str(), file.held.hash);
    }
}

#[test]
fn a_file_gone_from_the_server_restarts_from_the_manifest() {
    let v1 = served(sounding());
    let v2 = served(sounding().clip("slash", longer_slash()));
    let changed = v1.manifest.index.hash.clone();
    let server = FakeServer::new(v1);
    *server.deploy_on_404.lock().unwrap() = Some((changed, v2));
    let store = TestStore::default();

    let synced = run(&server, &store).expect("the sync restarts and finishes");

    assert_eq!(server.manifests_requested(), 2);
    assert_eq!(synced.manifest, server.served.lock().unwrap().manifest);
    assert_eq!(synced.assets.len(), assets_of(&synced));
    assert!(server.deploy_on_404.lock().unwrap().is_none());
}

/// However many files a game holds, a deploy that changes one fetches that file and the few
/// pages of the index above it.
#[test]
fn a_deploy_fetches_only_what_changed_and_drops_what_it_replaced() {
    let many = || (0..600).fold(sounding(), |game, at| game.sfx(&format!("clip_{at}")));
    let server = FakeServer::new(served(many()));
    let store = TestStore::default();
    run(&server, &store).expect("the first visit syncs");
    let before: HashSet<String> = store.hashes().into_iter().collect();
    *server.served.lock().unwrap() = served(many().clip("clip_300", longer_slash()));
    server.forget_requests();
    run(&server, &store).expect("the deploy syncs");
    let requested: HashSet<String> = server.requested_hashes().into_iter().collect();
    assert_eq!(
        requested
            .iter()
            .filter(|hash| !before.contains(*hash))
            .count(),
        requested.len(),
        "nothing it held is fetched again"
    );
    assert!(
        requested.len() <= 3,
        "the clip and the pages above it, not {} files",
        requested.len()
    );

    let after = sounding()
        .edit("class", "hero", |row| row["name"] = "Wanderer".into())
        .clip("slash", longer_slash());
    let server = FakeServer::new(served(sounding()));
    let store = TestStore::default();
    let v1 = run(&server, &store).expect("the first visit syncs");
    let pages_before: HashSet<String> = server
        .served
        .lock()
        .unwrap()
        .pages()
        .map(str::to_owned)
        .collect();
    let old_sound = v1
        .files
        .iter()
        .find(|file| file.path == slash_clip())
        .expect("the sound is indexed")
        .clone();

    *server.served.lock().unwrap() = served(after);
    server.forget_requests();
    let v2 = run(&server, &store).expect("the deploy syncs");

    let new_sound = v2
        .files
        .iter()
        .find(|file| file.path == old_sound.path)
        .expect("the sound is still indexed")
        .clone();
    let renamed = v2
        .files
        .iter()
        .find(|file| file.is_row() && !v1.files.contains(file))
        .expect("the renamed class is indexed anew");
    let requested: HashSet<String> = server.requested_hashes().into_iter().collect();
    let expected: HashSet<String> = server
        .served
        .lock()
        .unwrap()
        .pages()
        .filter(|page| !pages_before.contains(*page))
        .map(str::to_owned)
        .chain([renamed.held.hash.clone(), new_sound.held.hash.clone()])
        .collect();
    assert_eq!(requested, expected);
    assert_eq!(
        v2.changed_assets(&v1),
        std::slice::from_ref(&old_sound.path)
    );
    assert!(!v2.manifest.same_content(&v1.manifest));
    let kept: HashSet<String> = store.hashes().into_iter().collect();
    assert!(!kept.contains(&old_sound.held.hash));
    assert!(!kept.contains(&v1.manifest.index.hash));
    assert_eq!(kept, expected_hashes(&server.served.lock().unwrap(), &v2));
}

#[test]
fn a_store_that_refuses_writes_keeps_the_visit_in_memory() {
    let server = FakeServer::new(served(sounding()));
    let store = TestStore::refusing_writes();

    let synced = run(&server, &store).expect("the visit still syncs");

    assert!(synced.memory_only);
    assert_eq!(synced.assets.len(), assets_of(&synced));
    assert!(store.hashes().is_empty());
    assert!(
        synced
            .files
            .iter()
            .filter(|file| !file.is_row())
            .all(|file| block_on(synced.assets.read(&file.path)).is_some()),
        "every asset reads from memory"
    );
}

#[test]
fn another_build_is_refused_before_anything_downloads() {
    let server = FakeServer::new(served(sounding()));
    let store = TestStore::default();

    let refused = block_on(sync(
        server.clone(),
        &store,
        "0badf00d",
        quickly(),
        SyncStatus::default(),
    ));

    assert_eq!(
        refused.err(),
        Some(SyncError::OtherBuild {
            server: version::build().to_owned()
        })
    );
    assert!(server.requested_hashes().is_empty());
    assert!(store.hashes().is_empty());
}

/// A file of a game may state media of its own in place of what its type's default file names, and
/// a game may hold no file of a type that has a default file: what a visit fetches loads whole all
/// the same, as the very game the server runs.
#[test]
fn what_a_visit_fetches_loads_whole_when_only_a_default_file_names_some_media() {
    let own_picture = game()
        .asset("interface/cursors/attack.png", png(1, 1))
        .asset("art/pickaxe.png", png(2, 2))
        .edit_settings(|settings| {
            settings["interface"]["cursors"]["attack"]["picture"] = json!("art/pickaxe.png");
        });
    let own_sound = game()
        .pond()
        .asset("water/calm.wav", wav())
        .asset("water/lapping.wav", longer_slash())
        .edit_default("liquid", |liquid| {
            liquid["sounds"] = json!({ "still": "water/calm.wav" });
        })
        .edit("liquid", testkit::POND, |pond| {
            pond["sounds"] = json!({ "still": "water/lapping.wav", "reach": 5.0 });
        });
    let no_effect = game()
        .asset("shapes/ring.glb", glb_naming_image("glow.png"))
        .asset("shapes/glow.png", png(4, 4))
        .default_file(
            "effect",
            json!({ "lasts": 1.0, "layers": [{ "type": "model", "model": "shapes/ring.glb" }] }),
        );
    let mut refused: Vec<String> = Vec::new();
    for (what, game) in [
        ("a picture", own_picture),
        ("a sound", own_sound),
        ("a model and the picture it draws with", no_effect),
    ] {
        let registry = game.registry();
        let server = FakeServer::new(served(game));
        let synced = run(&server, &TestStore::default()).expect("the visit syncs");
        let folder = Arc::new(synced.folder());

        let loaded = load(
            registry,
            folder.clone(),
            version::build(),
            "the synced game did not load",
            LoadPurpose::Play,
        );

        match loaded {
            Ok(content) => assert!(
                is_content_of(&synced.manifest, registry, &content, folder.as_ref())
                    .expect("the folder reads"),
                "{what}: a visitor holds the game the server runs"
            ),
            Err(report) => refused.push(format!("{what}: {report}")),
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// The rows arrive ahead of the media, so a first visit already has the game's words to tell how
/// the media's download goes.
#[test]
fn a_first_visit_reads_the_games_words_before_its_media_downloads() {
    let server = FakeServer::new(served(sounding()));
    let status = SyncStatus::default();
    let heard: Arc<Mutex<Option<Messages>>> = Arc::default();
    *server.before_media.lock().unwrap() = Some(Box::new({
        let status = status.clone();
        let heard = heard.clone();
        move || {
            let rows = status.rows().expect("the rows arrived before the media");
            *heard.lock().unwrap() = messages::read_alone(rows);
        }
    }));

    block_on(sync(
        server.clone(),
        &TestStore::default(),
        version::build(),
        quickly(),
        status,
    ))
    .expect("it syncs");

    let content = sounding().load();
    assert_eq!(
        heard.lock().unwrap().as_ref(),
        Some(messages::of(&content)),
        "the words read early are the game's"
    );
}

/// A streamed part, as the tiles of an area's ground are, is left out of the sync and fetched as it
/// is first read, then kept in the store like the rest: the visit after keeps it without a fetch.
#[test]
fn a_streamed_part_is_fetched_as_it_is_first_read_and_kept() {
    let rows = [
        "........", "........", "........", "...#....", "........", "........", "........",
        "........",
    ];
    let server = FakeServer::new(served(sounding().area("cove", &Map::of(&rows), json!([]))));
    let store = TestStore::default();
    let synced = run(&server, &store).expect("it syncs");
    let indexed = |ending: &str| {
        synced
            .files
            .iter()
            .find(|file| file.path.ends_with(ending))
            .unwrap_or_else(|| panic!("{ending} is indexed"))
            .clone()
    };
    let tile = indexed("paint/0_0_0.png");
    assert!(tile.streamed);
    assert!(!server.requested_hashes().contains(&tile.held.hash));
    assert!(!store.hashes().contains(&tile.held.hash));

    server.forget_requests();
    let bytes = block_on(synced.assets.read(&tile.path)).expect("the tile reads");
    assert_eq!(FileHash::of(&bytes).hash, tile.held.hash);
    assert_eq!(
        server.requested_hashes(),
        std::slice::from_ref(&tile.held.hash)
    );
    assert!(store.hashes().contains(&tile.held.hash));
    server.forget_requests();
    assert!(block_on(synced.assets.read(&tile.path)).is_some());
    assert!(server.requested_hashes().is_empty(), "kept once fetched");

    run(&server, &store).expect("the next visit syncs");
    assert!(store.hashes().contains(&tile.held.hash), "a visit keeps it");
}

#[test]
fn whoever_holds_a_game_folder_knows_whether_a_server_runs_that_game() {
    let manifest = served(sounding()).manifest;
    let holds = |game: Game| {
        let folder = game.folder();
        let registry = game.registry();
        let content = game.load();
        is_content_of(&manifest, registry, &content, &folder).expect("the folder reads")
    };

    assert!(holds(sounding()));
    assert!(
        !holds(sounding().edit("class", "hero", |row| row["name"] = "Wanderer".into())),
        "a row that differs is another game"
    );
    assert!(
        !holds(sounding().clip("slash", longer_slash())),
        "media that differs is another game"
    );
}

/// Models lie in many folders with a copy each of an image they share, and models naming copies
/// of the same bytes draw them from one texture, whether the game was synced or is read from a
/// folder as it was loaded: the copies load once, and an image of other bytes loads
/// apart. A copy that comes to hold other bytes is drawn apart once the assets are read anew and
/// the models the reader tells of are read again.
#[test]
fn models_naming_copies_of_one_image_draw_it_from_one_texture() {
    let bark = png(4, 4);
    let prop = |game: Game, name: &str, image: &str, bytes: &[u8]| {
        let image = format!("{name}/{image}");
        game.prop(name, json!([]))
            .part("prop", name, ".glb", glb_naming_image(&image))
            .file(&image, bytes.to_vec())
    };
    let woods = |elm_bark: &[u8]| {
        let game = prop(game(), "oak", "textures/bark.png", &bark);
        let game = prop(game, "elm", "textures/elm-bark.png", elm_bark);
        prop(game, "ash", "textures/bark.png", &png(8, 8))
    };
    let synced = |game: Game| {
        run(&FakeServer::new(served(game)), &TestStore::default())
            .expect("it syncs")
            .assets
    };
    let read = |game: Game| {
        let folder = game.folder();
        let copies = AssetCopies::in_folder(&folder, game.load().built::<FileHashes>());
        SyncedAssets::read_from(Arc::new(folder), Arc::new(copies))
    };
    let readings: [(&str, &dyn Fn(Game) -> SyncedAssets); 2] =
        [("synced", &synced), ("read from a folder", &read)];
    for (how, assets_of) in readings {
        let files = SyncedAssetReader::default();
        files.replace(assets_of(woods(&bark)));
        let mut app = drawing_models(&files);
        let model = |name: &str| format!("{}.glb", testkit::path("prop", name));
        let (work, assets) = (
            app.world().resource::<Work>(),
            app.world().resource::<AssetServer>(),
        );
        let models: Vec<Handle<Gltf>> = ["oak", "elm", "ash"]
            .into_iter()
            .map(|name| assets::model(work, assets, model(name)))
            .collect();
        testkit::until(&mut app, |app| {
            let assets = app.world().resource::<AssetServer>();
            models.iter().all(|model| {
                let state = assets.recursive_dependency_load_state(model);
                assert!(
                    !state.is_failed(),
                    "{how}: a model fails to load: {state:?}"
                );
                state.is_loaded()
            })
        });
        let textures = textures_of(app.world(), &models);
        assert_eq!(
            textures[0], textures[1],
            "{how}: copies of one image are one texture"
        );
        assert_ne!(
            textures[0], textures[2],
            "{how}: an image of other bytes is a texture of its own"
        );

        let renamed = files.replace(assets_of(woods(&png(6, 6))));
        for model in &renamed {
            assets::reload(app.world_mut(), model);
        }
        testkit::until(&mut app, |app| {
            let textures = textures_of(app.world(), &models);
            textures.len() == models.len() && textures[0] != textures[1]
        });
    }
}

/// A server may take a request and never answer it: whatever waits for that file, the rest loads, and
/// the next sync's assets take over at once, from where what waited loads.
#[test]
fn a_fetch_that_never_answers_holds_up_neither_other_assets_nor_the_next_sync() {
    let names: Vec<String> = (0..THREADS_OUTNUMBERED)
        .map(|at| format!("lost{at}"))
        .collect();
    let game = || {
        let bark = |game: Game, (at, name): (usize, &str)| {
            let image = format!("{name}/bark.png");
            game.prop(name, json!([]))
                .part("prop", name, ".glb", glb_naming_image(&image))
                .file(&image, png(4 + at as u32, 4))
        };
        let names = names.iter().map(String::as_str).chain(["kept"]);
        names.enumerate().fold(game(), bark)
    };
    let server = FakeServer::new(served(game()));
    let store = TestStore::default();
    let synced = run(&server, &store).expect("it syncs");
    let model = |name: &str| format!("{}.glb", testkit::path("prop", name));
    for name in &names {
        let file = synced.files.iter().find(|file| file.path == model(name));
        let hash = &file.expect("the model is indexed").held.hash;
        store.drop_entry(hash);
        server.unanswered.lock().unwrap().insert(hash.clone());
    }
    let files = SyncedAssetReader::default();
    files.replace(synced.assets);
    let mut app = drawing_models(&files);
    let load = |app: &App, name: &str| -> Handle<Gltf> {
        let world = app.world();
        assets::model(
            world.resource::<Work>(),
            world.resource::<AssetServer>(),
            model(name),
        )
    };
    let loaded = |app: &mut App, model: &Handle<Gltf>| {
        let assets = app.world().resource::<AssetServer>();
        assets.is_loaded_with_dependencies(model)
    };
    let lost: Vec<Handle<Gltf>> = names.iter().map(|name| load(&app, name)).collect();
    testkit::until(&mut app, |_| {
        let asked = server.requested_hashes();
        let unanswered = server.unanswered.lock().unwrap();
        unanswered.iter().all(|hash| asked.contains(hash))
    });

    let kept = load(&app, "kept");
    testkit::until(&mut app, |app| loaded(app, &kept));

    let again = run(&FakeServer::new(served(game())), &TestStore::default()).expect("it syncs");
    files.replace(again.assets);
    for name in &names {
        assets::reload(app.world_mut(), &model(name));
    }
    testkit::until(&mut app, |app| lost.iter().all(|model| loaded(app, model)));
}

/// More fetches than any machine's pool for reading assets has threads.
const THREADS_OUTNUMBERED: usize = 8;

/// An app that loads models through `files` and draws their textures.
fn drawing_models(files: &SyncedAssetReader) -> App {
    let mut app = App::new();
    files.register(&mut app);
    app.add_plugins(WorkPlugin);
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        bevy::mesh::MeshPlugin,
        GltfPlugin::default(),
    ))
    .insert_resource(CompressedImageFormatSupport(CompressedImageFormats::NONE))
    .init_asset::<Image>()
    .register_asset_loader(PngLoader);
    app.finish();
    app.cleanup();
    app
}

/// The texture each of `models` colours its first material with, of those loaded.
fn textures_of(world: &World, models: &[Handle<Gltf>]) -> Vec<AssetId<Image>> {
    models
        .iter()
        .filter_map(|model| {
            let model = world.resource::<Assets<Gltf>>().get(model)?;
            let material = world
                .resource::<Assets<GltfMaterial>>()
                .get(&model.materials[0])?;
            Some(material.base_color_texture.as_ref()?.id())
        })
        .collect()
}

/// A small game with a sound to fetch.
fn sounding() -> Game {
    game().sfx("slash")
}

fn slash_clip() -> String {
    format!("{}.wav", testkit::path("sound", "slash"))
}

fn longer_slash() -> Vec<u8> {
    let mut slash = wav();
    slash.extend([0; 16]);
    slash
}

fn served(game: Game) -> ServedContent {
    let folder = game.folder();
    let registry = game.registry();
    let content = game.load();
    ServedContent::new(
        registry,
        &content,
        Arc::new(folder),
        version::build(),
        "Rift",
    )
    .expect("the folder is served")
}

/// How many of the files a visit synced are assets rather than rows.
fn assets_of(synced: &SyncedContent) -> usize {
    synced.files.iter().filter(|file| !file.is_row()).count()
}

fn quickly() -> SyncPolicy {
    SyncPolicy {
        timeout: Duration::from_secs(5),
        backoff: Backoff {
            first: Seconds(0.001),
            longest: Seconds(0.002),
        },
        ..SyncPolicy::default()
    }
}

fn run(server: &Arc<FakeServer>, store: &ContentStore) -> Result<SyncedContent, SyncError> {
    block_on(sync(
        server.clone(),
        store,
        version::build(),
        quickly(),
        SyncStatus::default(),
    ))
}

/// Every file a visit fetches and keeps: the pages of the index, and all it names but the
/// streamed parts, which it fetches only as they are read.
fn expected_hashes(served: &ServedContent, synced: &SyncedContent) -> HashSet<String> {
    synced
        .files
        .iter()
        .filter(|file| !file.streamed)
        .map(|file| file.held.hash.clone())
        .chain(served.pages().map(str::to_owned))
        .collect()
}

struct FakeServer {
    served: Mutex<ServedContent>,
    requests: Mutex<Vec<String>>,
    corrupt_once: Mutex<HashSet<String>>,
    deploy_on_404: Mutex<Option<(String, ServedContent)>>,
    before_media: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The hashes whose requests are taken and never answered.
    unanswered: Mutex<HashSet<String>>,
}

impl FakeServer {
    fn new(served: ServedContent) -> Arc<FakeServer> {
        Arc::new(FakeServer {
            served: Mutex::new(served),
            requests: Mutex::new(Vec::new()),
            corrupt_once: Mutex::new(HashSet::new()),
            deploy_on_404: Mutex::new(None),
            before_media: Mutex::new(None),
            unanswered: Mutex::default(),
        })
    }

    fn requested_hashes(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|path| path.strip_prefix(FILES))
            .map(str::to_owned)
            .collect()
    }

    fn manifests_requested(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|path| *path == MANIFEST)
            .count()
    }

    fn forget_requests(&self) {
        self.requests.lock().unwrap().clear();
    }
}

impl ContentSource for FakeServer {
    fn get(&self, path: &str) -> BoxFuture<'static, Result<Vec<u8>, FetchFailure>> {
        self.requests.lock().unwrap().push(path.to_owned());
        let hash = path.strip_prefix(FILES);
        if hash.is_some_and(|hash| self.unanswered.lock().unwrap().contains(hash)) {
            return Box::pin(future::pending());
        }
        let media = path.strip_prefix(FILES).is_some_and(|hash| {
            let served = self.served.lock().unwrap();
            served
                .path(hash)
                .is_some_and(|path| AssetKind::of(path).is_some())
        });
        if media && let Some(before) = self.before_media.lock().unwrap().take() {
            before();
        }
        let result = if path == MANIFEST {
            Ok(serde_json::to_vec(&self.served.lock().unwrap().manifest).expect("a manifest"))
        } else if let Some(hash) = path.strip_prefix(FILES) {
            let gone = self
                .deploy_on_404
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(missing, _)| missing == hash);
            if gone {
                let (_, next) = self.deploy_on_404.lock().unwrap().take().expect("a deploy");
                *self.served.lock().unwrap() = next;
                Err(FetchFailure::Status {
                    status: 404,
                    body: String::new(),
                })
            } else if self.corrupt_once.lock().unwrap().remove(hash) {
                Ok(b"not the file".to_vec())
            } else {
                self.served
                    .lock()
                    .unwrap()
                    .file(hash)
                    .map(|bytes| bytes.to_vec())
                    .ok_or(FetchFailure::Status {
                        status: 404,
                        body: String::new(),
                    })
            }
        } else {
            Err(FetchFailure::Status {
                status: 400,
                body: String::new(),
            })
        };
        Box::pin(std::future::ready(result))
    }
}

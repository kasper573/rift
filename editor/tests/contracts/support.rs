use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ui::egui;

use editor::app::{Editor, EditorLaunch};
use editor::busy::Progress;
use editor::doc::SceneEdit;
use editor::import::elsewhere;
use editor::messages::EditorMessage;
use editor::project::{Project, ProjectFiles};
use editor::schema::SchemaShapes;
use editor::shown::{self, ShownStage};
use editor::tabs::EditorPage;
use editor::user::{EditorSettings, UserFolder};
use editor::views::area::draw::{self, CardSet, Gesture};
use editor::views::area::kinds::{Armed, Kind};
use editor::views::area::nodes::SceneTree;
use editor::views::area::{AreaSnapshot, view_key};
use engine::core::content::files::without_extension;
use engine::core::content::over::Over;
use engine::core::content::{Content, ContentFile, ContentScope, fields_file, table_of, write};
use engine::core::math::Pos;
use engine::core::script::NodeDoes;
use engine::core::units::Meters;
use engine::core::work::{Work, WorkAtRest, wait_for};
use engine::systems::GameSettings;
use engine::systems::area::scene::{SceneGroup, SceneNode, scene_file};
use engine::systems::area::steps::{Destination, SendToStep};
use engine::systems::area::thing::Thing;
use engine::systems::area::{AreaDef, AreaModule, AreaPlace};
use engine::systems::area_instance::steps::EnterInstanceStep;
use engine::systems::interact::ThingUse;
use engine::systems::movement::Bodies;
use engine::systems::registry;
use serde_json::json;
use testkit::{Game, Map};

/// The area every game of the editor's tests starts in.
pub const AREA: &str = "start";

/// The path of the area every game of the editor's tests starts in.
pub fn area() -> String {
    testkit::path("area", AREA)
}

/// A whole game of nothing but a field to start in and the rows the engine itself requires,
/// written to `folder`, which it returns.
pub fn game_folder(folder: PathBuf) -> PathBuf {
    game().write_to(&folder);
    folder
}

pub fn game() -> Game {
    game_from(Game::new())
}

/// `start` made the game every test of the editor starts from: what `start` declares stands, and
/// the engine's own rows are filled in around it.
pub fn game_from(start: Game) -> Game {
    start
        .area(AREA, &Map::open(8, 8), json!([]))
        .hero(AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
}

pub fn game_name(folder: &Path) -> String {
    let folder = Arc::new(engine::core::content::FilesystemFolder(
        folder.to_path_buf(),
    ));
    engine::core::content::FolderReader::new(engine::systems::registry(), folder)
        .settings::<GameSettings>()
        .expect("the settings read")
        .name
        .into()
}

/// The game the editor holds as the loader's writer writes it, which is what the check of a whole
/// game holds every file to.
fn as_the_game_writes(editor: &mut Editor) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder to write to");
    let project = settled(editor);
    assert_eq!(*project.gaps, [], "the game lacks nothing");
    let content = project.content.clone().expect("the folder loads");
    write(registry(), content, folder.path()).expect("the game writes");
    folder
}

/// Holds every file `act`, the last step, wrote, of those that state what a thing holds as JSON or
/// as the fields its code opens with, to what the loader's writer makes of it: how many it held.
pub fn written_as_the_game_writes_it(editor: &mut Editor, act: &str) -> usize {
    let written = as_the_game_writes(editor);
    let project = editor.project.as_ref().expect("a project");
    let step = project.history.steps()[..project.history.applied()]
        .last()
        .unwrap_or_else(|| panic!("{act} is a step"));
    let states = |file: &str| {
        file.ends_with(".json") || without_extension(file).is_some_and(|of| fields_file(of) == file)
    };
    let after = step.after.iter().map(|after| after.file.clone());
    let scenes = step
        .scenes
        .iter()
        .map(|scene| match table_of(&scene.bundle) {
            Some(AreaDef::TABLE) => scene_file(&scene.bundle),
            _ => scene.bundle.clone(),
        });
    let files: Vec<String> = after
        .chain(scenes)
        .filter(|file| states(file) && project.files.contains(file))
        .collect();
    for file in &files {
        let ours = project.files.get(file).expect("its bytes");
        let games = std::fs::read(written.path().join(file)).expect("the game writes it");
        assert_eq!(
            String::from_utf8_lossy(&ours),
            String::from_utf8_lossy(&games),
            "{act}: {file}"
        );
    }
    files.len()
}

/// `game` written into `scratch` and open in an editor, its folder loading whole.
pub fn open(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let mut editor = open_as_is(game, scratch);
    settled(&mut editor);
    editor
}

/// `game` written into `scratch` and open in an editor, however it loads.
pub fn open_as_is(game: Game, scratch: &tempfile::TempDir) -> Editor {
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    reopen(scratch)
}

/// An editor with the game `scratch` holds open.
pub fn reopen(scratch: &tempfile::TempDir) -> Editor {
    let work = Work::default();
    let mut project = open_project_beside(&scratch.path().join("game"), work.clone());
    project.settle();
    let mut editor = Editor::new(
        UserFolder::at(scratch.path().join("user")),
        EditorSettings::default(),
        work,
    );
    editor.project = Some(project);
    editor
}

/// The project in `folder`, opened without settling.
pub fn open_project(folder: &Path) -> Project {
    open_project_beside(folder, Work::default())
}

fn open_project_beside(folder: &Path, work: Work) -> Project {
    let shapes = SchemaShapes::load();
    let progress = Progress::default();
    let folders = (folder, &*folder.with_file_name("aside"));
    wait_for(|off| Project::open(folders, (shapes, work), &progress, off)).expect("opens")
}

/// Deletes what is at `paths`, waiting for the game to load again: what the line tells of it.
pub fn delete(editor: &mut Editor, paths: Vec<String>) -> Option<EditorMessage> {
    editor::deletion::delete(editor, paths);
    judged(editor);
    editor.messages.newest().cloned()
}

/// Waits for the game to have loaded with all that was done, and with what was done otherwise where
/// a load refused it.
pub fn judged(editor: &mut Editor) {
    loop {
        files(editor);
        editor.tell_of_load();
        if !editor.project.as_ref().is_some_and(Project::loading) {
            return;
        }
    }
}

/// Waits until the views draw the game as its files stand, whether or not a load has judged it.
pub fn followed(editor: &mut Editor) -> &Project {
    let project = editor.project.as_mut().expect("a project");
    project.finish_following();
    project
}

/// What the editor's line says last, such as why a gesture laid nothing.
pub fn told(editor: &Editor) -> String {
    (editor.messages.newest()).map_or_else(String::new, |told| told.text.clone())
}

/// Why the last edit was taken back, where the game didn't load with it.
pub fn refused(editor: &mut Editor) -> Option<String> {
    files(editor);
    let project = editor.project.as_mut().expect("a project");
    project.take_refused().map(|taken| taken.refusal.sentence())
}

/// The project open in `editor` once what it is loading settles and the editor waits on nothing,
/// its folder loading whole.
pub fn settled(editor: &mut Editor) -> &Project {
    editor.finish_busy();
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    if let Some(report) = project.report.as_ref().filter(|_| !project.loads()) {
        panic!("{report}");
    }
    project
}

/// The project open in `editor` once everything done to it is on disk.
pub fn written(editor: &mut Editor) -> &mut Project {
    editor.finish_busy();
    let project = editor.project.as_mut().expect("a project");
    if let Err(refusal) = project.write_out() {
        panic!("{}: {}", refusal.file, refusal.reason);
    }
    project
}

/// Closes the open game, everything done to it being on disk then.
pub fn close(editor: &mut Editor) {
    editor.close_project();
    editor.finish_busy();
}

/// An editor started anew on the game `scratch` holds, as its user starts one: with the settings
/// and the undo history they left.
pub fn start(scratch: &tempfile::TempDir) -> Editor {
    let launch = EditorLaunch {
        folder: Some(scratch.path().join("game")),
        user: Some(scratch.path().join("user")),
        ..EditorLaunch::default()
    };
    let mut editor = launch.editor(Work::default());
    editor.finish_busy();
    editor
}

/// What `step` gives once it gives anything, `step` taken again until it does. What it waits for
/// comes of `work`: once that is at rest and further steps begin none, `awaited` never comes and
/// the test fails saying so. A step may show only what the one before it took in, so work at rest
/// is given a step to be taken in and another to show.
pub fn come<T>(work: &Work, awaited: &str, mut step: impl FnMut() -> Option<T>) -> T {
    let mut before = [None; 2];
    loop {
        if let Some(came) = step() {
            return came;
        }
        let now = work.at_rest();
        assert!(
            now.is_none() || before != [now; 2],
            "{awaited}: it never came, and nothing under way may bring it"
        );
        before = [before[1], now];
        std::thread::yield_now();
    }
}

/// Draws frames with `draw` until the editor waits on nothing they show, giving what the last of
/// them gave. What the frames begin beside them is on a frame after it is done, and may have the
/// next begin more; a layout takes a few frames of its own to come to rest.
pub fn settle<T>(editor: &mut Editor, mut draw: impl FnMut(&mut Editor) -> T) -> T {
    let work = editor.work.clone();
    loop {
        let rested = rested(&work);
        let [_, _, drawn] = [(); 3].map(|()| draw(editor));
        if work.at_rest() == Some(rested) {
            return drawn;
        }
    }
}

pub fn settle_files(editor: &mut Editor, mut draw: impl FnMut(&mut Editor)) {
    let stands = |editor: &Editor| {
        let project = editor.project.as_ref();
        let game = project.map(|project| (project.content_generation, project.files.revision()));
        (editor.work.at_rest(), game)
    };
    settle(editor, &mut draw);
    let drawn = stands(editor);
    files(editor);
    if drawn.0.is_none() || stands(editor) != drawn {
        settle(editor, draw);
    }
}

/// Where `work` stands once all of it that is under way has ended.
pub fn rested(work: &Work) -> WorkAtRest {
    loop {
        if let Some(rested) = work.at_rest() {
            return rested;
        }
        std::thread::yield_now();
    }
}

/// What the operating system brings: what a program that was started writes, or word of a file that
/// changed. No [`Work`] counts it, and how soon it comes is the machine's alone to say, so it is
/// waited for however long that takes.
pub fn brought<T>(mut by_now: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(brought) = by_now() {
            return brought;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Opens the model at `path` in the user's 3D program, waiting until it has started: what the
/// program is called, or why none did.
pub fn opened_elsewhere(editor: &mut Editor, path: &str) -> Result<String, String> {
    let (tell, told) = std::sync::mpsc::channel();
    elsewhere::open(editor, path, move |_, opened| {
        let _ = tell.send(opened);
    });
    editor.finish_busy();
    told.recv().expect("it is told how the opening went")
}

/// A program at `file` that runs `script`.
#[cfg(unix)]
pub fn program(file: &Path, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    std::fs::write(file, format!("#!/bin/sh\n{script}\n")).expect("a program");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("runs");
    file.to_path_buf()
}

/// Every file under `folder`, by its path there, with what it holds.
pub fn bytes_under(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let at = path.strip_prefix(folder).expect("under it").to_owned();
                found.insert(at, std::fs::read(&path).expect("a file"));
            }
        }
    }
    found
}

/// Draws a frame of the area view of `bundle` with `events`: what it drew.
pub fn area_frames(
    frames: &mut Frames,
    editor: &mut Editor,
    bundle: &str,
    events: Vec<egui::Event>,
) -> Drawn {
    frames.run(events, |ui| scene_and_stage(editor, ui, bundle))
}

/// Draws the view of `bundle` with `events` as far as it is worked out by now, saying whether its
/// stage was there to be pressed on in the frame after.
pub fn frame_by_now(
    frames: &mut Frames,
    editor: &mut Editor,
    bundle: &str,
    events: Vec<egui::Event>,
) -> bool {
    editor.follow_files();
    frames.run(events, |ui| scene_beside_stage(editor, ui, bundle));
    AreaSnapshot::for_bundle(editor, bundle).is_some()
}

/// Draws the view of `bundle` with `events` as a probe asks about it and has it place `spots` of
/// the ground, and once more, since the stage tells of a gesture what the frame before worked
/// out: what the stage told last.
pub fn stage_told(
    frames: &mut Frames,
    editor: &mut Editor,
    bundle: &str,
    spots: Vec<Pos<Meters>>,
    events: Vec<egui::Event>,
) -> ShownStage {
    let mut told = None;
    let mut draw = |frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, spots.clone());
            scene_and_stage(editor, ui, bundle);
            told = shown::pass(ui.ctx()).stage;
        });
    };
    draw(frames, editor, events);
    draw(frames, editor, Vec::new());
    told.expect("the stage tells a probe what it shows")
}

/// The view of `bundle` as the editor lays it out once it draws the game as its files stand: its
/// scene graph in the left panel, and the stage beside it.
fn scene_and_stage(editor: &mut Editor, ui: &mut egui::Ui, bundle: &str) {
    pictured(editor, bundle);
    scene_beside_stage(editor, ui, bundle);
}

/// The view of `bundle` as far as it is worked out by now: its scene graph in the left panel, and
/// the stage beside it.
pub fn scene_beside_stage(editor: &mut Editor, ui: &mut egui::Ui, bundle: &str) {
    ui::panel::column(ui, "scene", ui::panel::Side::Left, |ui| {
        editor::views::area::left(editor, ui, bundle);
    });
    editor::views::area::show(editor, ui, bundle);
}

/// Lays `gesture` on the stage of `bundle` with `card` in hand, as it was picked up and then
/// `set`: whether the gesture laid or took anything. The folder is settled after it.
pub fn lay(
    editor: &mut Editor,
    bundle: &str,
    card: &Armed,
    set: impl FnOnce(&mut CardSet),
    gesture: &Gesture,
) -> bool {
    let view = editor.views.area.ensure_view(bundle);
    view.drawing.disarm();
    view.drawing.arm(card.clone());
    set(&mut view.drawing.set);
    lay_held(editor, bundle, gesture)
}

/// Lays `gesture` on the stage of `bundle` with the card its view holds: whether the gesture
/// laid or took anything. The folder is settled after it.
pub fn lay_held(editor: &mut Editor, bundle: &str, gesture: &Gesture) -> bool {
    let view = editor.views.area.ensure_view(bundle);
    let card = view.drawing.armed().cloned().expect("a card in hand");
    let snapshot = shown(editor, bundle);
    let kind = Kind::of(&card, &snapshot.reader).expect("a card the game holds");
    let laid = lay_on(editor, &snapshot, &kind, gesture);
    files(editor);
    laid
}

/// Lays `gesture` of a card of `kind` on the stage as `snapshot` shows it, once the ground it
/// reads is at hand: whether it laid or took anything.
pub fn lay_on(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    kind: &Kind,
    gesture: &Gesture,
) -> bool {
    let step = |editor: &Editor| editor.project.as_ref().map(|project| project.files.step());
    let before = step(editor);
    let view = view_key(&snapshot.bundle);
    draw::lay(editor, &view, snapshot, kind, gesture);
    come(&editor.work.clone(), "the gesture laid", || {
        let mut laid = draw::lay_waiting(editor, &view, snapshot);
        while snapshot.area().missed_any() {
            snapshot.area().work_out_missed(testkit::off());
            laid = draw::lay_waiting(editor, &view, snapshot);
        }
        laid.then_some(())
    });
    editor.finish_busy();
    // What is poured is held by the view until the flood has spread.
    step(editor) != before || editor.views.area.view(&view).laying()
}

/// The open view of `bundle` as it shows the scene once it has caught up with its files, as the
/// frames after a change show it.
pub fn shown(editor: &mut Editor, bundle: &str) -> AreaSnapshot {
    let shown = come(
        &editor.work.clone(),
        "the scene as its files hold it",
        || {
            pictured(editor, bundle);
            AreaSnapshot::for_bundle(editor, bundle).filter(|shown| !shown.behind)
        },
    );
    let now = editor.project.as_ref().map(|project| project.files.step());
    assert_eq!(Some(shown.step), now, "it holds every change made");
    shown
}

/// Has the view of `bundle` draw the game as its files stand, whether or not they hold it.
pub fn pictured(editor: &mut Editor, bundle: &str) {
    let follows = |editor: &Editor| editor.project.as_ref().is_some_and(Project::following);
    loop {
        AreaSnapshot::for_bundle(editor, bundle);
        editor.follow_files();
        if !follows(editor) {
            return;
        }
        std::thread::yield_now();
    }
}

/// A thing named `name` at a point of the map, seen by nobody.
pub fn thing(name: &str) -> SceneNode {
    SceneNode::module(AreaModule::Thing(Thing {
        name: Some(name.to_owned()),
        used: Some(Over::whole(
            &ContentScope::new(),
            &ThingUse::titled(name.into()),
        )),
        ..Thing::at(Pos::new(1.5, 1.5))
    }))
}

/// A group named `name` holding `children`.
pub fn group(name: &str, children: Vec<SceneNode>) -> SceneNode {
    SceneNode::group(SceneGroup {
        name: Some(name.to_owned()),
        children,
    })
}

/// How many groups the start area of [`large_game`] holds, and how many things each.
pub const LARGE_GROUPS: usize = 8;
pub const LARGE_PER_GROUP: usize = 250;

/// A game whose start area holds a scene too large to check on a frame: `LARGE_GROUPS` groups
/// of `LARGE_PER_GROUP` things each.
pub fn large_game() -> Game {
    let scene: Vec<SceneNode> = (0..LARGE_GROUPS)
        .map(|g| {
            group(
                &format!("Group {g}"),
                (0..LARGE_PER_GROUP)
                    .map(|t| thing(&format!("thing {g}.{t}")))
                    .collect(),
            )
        })
        .collect();
    let written =
        engine::core::content::with_content(engine::core::content::ContentScope::new(), || {
            engine::systems::area::scene::write_nodes(&scene)
        })
        .0
        .expect("things of no other file write anywhere");
    Game::new()
        .area(AREA, &Map::open(64, 64), written)
        .hero(AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
}

/// `scene` restructured by `change`, as an edit to it restructures it.
pub fn restructured<R>(scene: &mut Vec<SceneNode>, change: impl FnOnce(&mut SceneTree) -> R) -> R {
    change(&mut SceneTree::new(&mut SceneEdit::new(scene)))
}

/// The name of each node of `nodes`, depth first.
pub fn names(nodes: &[SceneNode]) -> Vec<String> {
    let mut found = Vec::new();
    editor::views::area::nodes::walk(nodes, &mut |_, node| {
        found.push(node.name().unwrap_or_default().to_owned());
    });
    found
}

/// The scene of the area or saved group at `bundle` as its files read now: empty when it doesn't.
pub fn scene(editor: &Editor, bundle: &str) -> Vec<SceneNode> {
    editor::views::area::nodes::bundle_of(editor, bundle)
        .map_or_else(Vec::new, |read| read.nodes().to_vec())
}

/// The warp of the area at `bundle`, the one place of it that sends who steps in somewhere: its
/// outlines, and where it sends them.
pub fn warp_of(editor: &Editor, bundle: &str) -> (Vec<Vec<Pos<Meters>>>, Option<Pos<Meters>>) {
    let leads = |place: &AreaPlace| {
        let nodes = place.script.iter().flat_map(|script| script.nodes.values());
        let steps = nodes.filter_map(|node| match &node.does {
            NodeDoes::Step(step) => Some(step),
            NodeDoes::Trigger(_) => None,
        });
        let mut spots = steps.filter_map(|step| {
            let spot = match step.downcast_ref::<SendToStep>() {
                Some(sends) => match &sends.to {
                    Destination::Where(to) => to.spot(),
                    _ => None,
                },
                None => {
                    (step.downcast_ref::<EnterInstanceStep>()).and_then(|enters| enters.to.spot())
                }
            };
            Some(spot?.at)
        });
        spots.next()
    };
    let modules = editor::views::area::nodes::modules(&scene(editor, bundle));
    let warps: Vec<&AreaPlace> = modules
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Place(place) if leads(place).is_some() => Some(place),
            _ => None,
        })
        .collect();
    let [warp] = warps.as_slice() else {
        panic!("one warp in {bundle}, found {}", warps.len());
    };
    (warp.outlines.clone(), leads(warp))
}

/// What the project open in `editor` loads once what it is loading settles.
pub fn content(editor: &mut Editor) -> &Content {
    settled(editor).content.as_ref().expect("the folder loads")
}

/// The files of the project open in `editor` once what it is loading settles and the editor
/// waits on nothing, however they load.
pub fn files(editor: &mut Editor) -> &ProjectFiles {
    editor.finish_busy();
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    &project.files
}

/// The npcs living in the start area, by path, in the order its scene lists them.
pub fn residents(editor: &mut Editor) -> Vec<String> {
    files(editor);
    let reader = editor.reader().expect("a reader");
    editor::views::area::nodes::modules(&scene(editor, &area()))
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Life(life) => {
                let (npc, _) = editor::views::area::shapes::standing(life)?;
                reader.path_of(npc).map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

/// A view drawn frame after frame in one context on a screen of `screen`, as the editor draws it.
pub struct Frames {
    ctx: egui::Context,
    screen: egui::Vec2,
    time: f64,
    /// The files another program holds over the window.
    pub held_over: Vec<egui::HoveredFile>,
    /// The files another program lets go of over the window in the next frame.
    let_go: Vec<egui::DroppedFileHandle>,
    /// The text copied last.
    pub copied: Option<String>,
}

impl Frames {
    pub fn new(screen: egui::Vec2) -> Frames {
        let ctx = egui::Context::default();
        ui::apply(&ctx);
        Frames {
            ctx,
            screen,
            time: 0.0,
            held_over: Vec::new(),
            let_go: Vec::new(),
            copied: None,
        }
    }

    /// Has the next frame drawn `time` later than it would be.
    pub fn pass(&mut self, time: Duration) {
        self.time += time.as_secs_f64();
    }

    /// Where what has the keys stands.
    pub fn focused(&self) -> Option<egui::Rect> {
        ui::keys::focused(&self.ctx).map(|at| at.rect)
    }

    /// Whether something open over what is drawn covers `at`.
    pub fn covered(&self, at: egui::Pos2) -> bool {
        let over = self.ctx.layer_id_at(at);
        over.is_some_and(|over| over.order != egui::Order::Background)
    }

    /// Draws a frame of `events` with `show`, giving the texts it drew: while the forms it shows
    /// have their schemas made beside the frames, the frames after, until the editor shows them.
    pub fn run(&mut self, events: Vec<egui::Event>, mut show: impl FnMut(&mut egui::Ui)) -> Drawn {
        let mut drawn = self.once(events, &mut show);
        while editor::schema::wait_for_missed() {
            drawn = self.once(Vec::new(), &mut show);
        }
        drawn
    }

    /// Where the control that a screen reader calls `name` stands in what `show` draws.
    pub fn called(&mut self, name: &str, mut show: impl FnMut(&mut egui::Ui)) -> egui::Rect {
        self.ctx.enable_accesskit();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.screen)),
            time: Some(self.time),
            ..Default::default()
        };
        let output = self.ctx.run_ui(input, &mut show);
        self.ctx.disable_accesskit();
        let told = output
            .platform_output
            .accesskit_update
            .expect("it was told");
        let mut nodes = told.nodes.iter();
        let bounds =
            nodes.find_map(|(_, node)| (node.label() == Some(name)).then(|| node.bounds()));
        let at = bounds
            .flatten()
            .unwrap_or_else(|| panic!("{name} is a control"));
        let corner = |x: f64, y: f64| egui::pos2(x as f32, y as f32);
        egui::Rect::from_min_max(corner(at.x0, at.y0), corner(at.x1, at.y1))
    }

    fn once(&mut self, events: Vec<egui::Event>, show: &mut impl FnMut(&mut egui::Ui)) -> Drawn {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.screen)),
            time: Some(self.time),
            hovered_files: self.held_over.clone(),
            dropped_files: std::mem::take(&mut self.let_go),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, show);
        output.textures_delta.clear();
        for command in std::mem::take(&mut output.platform_output.commands) {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = Some(text);
            }
        }
        let mut texts = Vec::new();
        let mut clips = Vec::new();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut texts);
            clips.resize(texts.len(), clipped.clip_rect);
        }
        Drawn(texts, clips)
    }
}

/// The texts a frame drew, each where it was drawn, and what each was clipped to.
#[derive(Debug, Default)]
pub struct Drawn(pub Vec<(String, egui::Rect)>, Vec<egui::Rect>);

impl Drawn {
    /// Where `text` is drawn, the first place when it is drawn more than once.
    pub fn rect(&self, text: &str) -> Option<egui::Rect> {
        self.0
            .iter()
            .find(|(drawn, _)| drawn == text)
            .map(|(_, rect)| *rect)
    }

    /// Where `text` is drawn in view: the first place its middle is not clipped away, as a row
    /// scrolled out of its list is.
    pub fn seen(&self, text: &str) -> Option<egui::Rect> {
        self.0
            .iter()
            .zip(&self.1)
            .find(|((drawn, rect), clip)| drawn == text && clip.contains(rect.center()))
            .map(|((_, rect), _)| *rect)
    }

    /// The middle of the last place `text` is drawn.
    pub fn at(&self, text: &str) -> egui::Pos2 {
        self.0
            .iter()
            .rev()
            .find(|(drawn, _)| drawn == text)
            .map(|(_, rect)| rect.center())
            .unwrap_or_else(|| panic!("{text} is drawn: {self:?}"))
    }

    /// The middle of the choice of a menu titled `title`, what it is told of under it.
    pub fn choice(&self, title: &str) -> egui::Pos2 {
        let titled = |text: &str| text.split_once('\n').map_or(text, |(first, _)| first) == title;
        let mut drawn = self.0.iter().rev();
        drawn
            .find(|(text, _)| titled(text))
            .map(|(_, rect)| rect.center())
            .unwrap_or_else(|| panic!("{title} is offered: {self:?}"))
    }

    /// The middle of the first place `text` is drawn at after the last place `after` is.
    pub fn following(&self, after: &str, text: &str) -> egui::Pos2 {
        let from = self.0.iter().rposition(|(drawn, _)| drawn == after);
        let from = from.unwrap_or_else(|| panic!("{after} is drawn: {self:?}"));
        let next = self.0[from..].iter().find(|(drawn, _)| drawn == text);
        next.map(|(_, rect)| rect.center())
            .unwrap_or_else(|| panic!("{text} is drawn after {after}: {self:?}"))
    }

    /// The middle of the place `text` is drawn at after `before` others.
    pub fn nth(&self, text: &str, before: usize) -> egui::Pos2 {
        let drawn = self.0.iter().filter(|(drawn, _)| drawn == text);
        drawn
            .map(|(_, rect)| rect.center())
            .nth(before)
            .unwrap_or_else(|| panic!("{text} is drawn {before} times before: {self:?}"))
    }

    /// The middle of the leftmost place `text` is drawn in view.
    pub fn leftmost(&self, text: &str) -> egui::Pos2 {
        self.0
            .iter()
            .zip(&self.1)
            .filter(|((drawn, rect), clip)| drawn == text && clip.contains(rect.center()))
            .map(|((_, rect), _)| rect.center())
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap_or_else(|| panic!("{text} is in view: {self:?}"))
    }

    pub fn any(&self, holds: impl Fn(&str) -> bool) -> bool {
        self.0.iter().any(|(text, _)| holds(text))
    }
}

/// The frames of a click at `at`: the pointer moving there, pressing, then letting go.
pub fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ]
}

/// The wheel turned down over `at`.
pub fn wheel_down(at: egui::Pos2) -> Vec<egui::Event> {
    let down = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    vec![egui::Event::PointerMoved(at), down]
}

/// The frames of the pointer dragging what is at `from` to `to`.
pub fn drag(from: egui::Pos2, to: egui::Pos2) -> [Vec<egui::Event>; 5] {
    let [over, press, _] = click(from);
    let [there, _, release] = click(to);
    let halfway = vec![egui::Event::PointerMoved(from + (to - from) / 2.0)];
    [over, press, halfway, there, release]
}

/// A press and release of `key` held with `modifiers`, in one frame.
pub fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    let held = (!modifiers.is_none()).then_some(egui::Event::ModifiersChanged(modifiers));
    held.into_iter()
        .chain([true, false].map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }))
        .collect()
}

fn texts_of(shape: &egui::Shape, texts: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                texts_of(shape, texts);
            }
        }
        _ => {}
    }
}

#[derive(Debug)]
struct LetGo(PathBuf);

impl egui::DroppedFile for LetGo {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

/// The editor's whole window drawn frame after frame, worked by what it shows.
pub struct Window(Frames);

impl Window {
    pub fn new(width: f32) -> Window {
        Window(Frames::new(egui::vec2(width, 900.0)))
    }

    /// One tall enough that a page shows whole.
    pub fn tall() -> Window {
        Window(Frames::new(egui::vec2(1600.0, 4000.0)))
    }

    /// One so low that a page shows only in part.
    pub fn low() -> Window {
        Window(Frames::new(egui::vec2(1600.0, 500.0)))
    }

    /// Draws the editor while another program holds `files` over it.
    pub fn held_over(&mut self, editor: &mut Editor, files: &[&str]) -> Drawn {
        let files = files.iter().map(|file| egui::HoveredFile {
            path: Some(file.into()),
            ..Default::default()
        });
        self.0.held_over = files.collect();
        self.frame(editor, Vec::new())
    }

    /// Draws the editor as another program lets go of `file` over it.
    pub fn let_go(&mut self, editor: &mut Editor, file: &Path) -> Drawn {
        self.0.held_over.clear();
        self.0.let_go = vec![Arc::new(LetGo(file.to_owned()))];
        self.frame(editor, Vec::new())
    }

    /// Draws a frame with `events`, then as many more as things take to settle.
    pub fn frame(&mut self, editor: &mut Editor, events: Vec<egui::Event>) -> Drawn {
        self.pass(editor, events);
        editor.finish_busy();
        settle(editor, |editor| self.pass(editor, Vec::new()))
    }

    /// Draws one frame with `events`, whatever is still under way.
    pub fn pass(&mut self, editor: &mut Editor, events: Vec<egui::Event>) -> Drawn {
        let drawn = self.0.run(events, |ui| {
            editor::shown::begin(ui.ctx(), false, Vec::new());
            editor::shell::show(editor, ui.ctx());
        });
        editor.follow_files();
        drawn
    }

    /// Draws a frame and gives what it tells a probe of itself.
    pub fn told(&mut self, editor: &mut Editor) -> editor::shown::ShownPass {
        self.frame(editor, Vec::new());
        let mut told = editor::shown::ShownPass::default();
        self.0.run(Vec::new(), |ui| {
            editor::shown::begin(ui.ctx(), true, Vec::new());
            editor::shell::show(editor, ui.ctx());
            told = editor::shown::pass(ui.ctx());
        });
        told
    }

    pub fn press(&mut self, editor: &mut Editor, pressed: egui::Key, held: egui::Modifiers) {
        self.frame(editor, key(pressed, held));
        self.frame(
            editor,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        );
    }

    pub fn type_text(&mut self, editor: &mut Editor, text: &str) -> Drawn {
        self.frame(editor, vec![egui::Event::Text(text.to_owned())])
    }

    /// Clicks `text` where it shows leftmost, as a row of the list panel does beside its page.
    pub fn click(&mut self, editor: &mut Editor, text: &str) -> Drawn {
        self.click_with(editor, text, egui::PointerButton::Primary)
    }

    pub fn click_with(
        &mut self,
        editor: &mut Editor,
        text: &str,
        button: egui::PointerButton,
    ) -> Drawn {
        let at = self.frame(editor, Vec::new()).leftmost(text);
        self.click_at(editor, at, button)
    }

    pub fn click_at(
        &mut self,
        editor: &mut Editor,
        at: egui::Pos2,
        button: egui::PointerButton,
    ) -> Drawn {
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(editor, vec![egui::Event::PointerMoved(at)]);
        self.frame(editor, vec![press(true)]);
        self.frame(editor, vec![press(false)])
    }

    /// Where what has the keys stands.
    pub fn focused(&self) -> Option<egui::Rect> {
        self.0.focused()
    }

    /// Clicks at `at` with `held` down.
    pub fn click_holding(&mut self, editor: &mut Editor, at: egui::Pos2, held: egui::Modifiers) {
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: held,
        };
        self.frame(editor, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let holding = egui::Event::ModifiersChanged(held);
            self.frame(editor, vec![holding, press(pressed)]);
        }
        let let_go = egui::Event::ModifiersChanged(egui::Modifiers::NONE);
        self.frame(editor, vec![let_go]);
    }
}

/// The page of the table of `table`.
pub fn of_table(table: &str) -> EditorPage {
    EditorPage::Spreadsheet {
        table: table.to_owned(),
    }
}

/// How far apart two bodies of the open game stand when they just touch.
pub fn spacing(editor: &Editor) -> Meters {
    Bodies::of(&editor.loaded().expect("the game loads"))
        .expect("the game knows its bodies")
        .spacing()
}

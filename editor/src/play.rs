use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use engine::core::content::{
    Content, ContentFile, ContentScope, FileHashes, LoadReport, with_content,
};
use engine::core::units::HourOfDay;
use engine::core::work;
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::class::ClassDef;
use engine::systems::launch::{
    self, BUILD_INFO_FLAG, BuildInfo, CLIENT_ENV_PREFIX, ClientConfig, ReadyLine,
    SERVER_ENV_PREFIX, ServerConfig, ServerReady, TEST_CHARACTER_ROUTE, TestCharacterRequest,
    fake_token,
};
use engine::systems::player::standing::{CarriedCharacter, GameNames, StandingCharacter};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::probe::EditorPlay;
use process_wrap::std::{ChildWrapper, CommandWrap};
use tempfile::TempDir;
use ui::controls::{self, Pill};
use ui::egui::{self, Ui};
use ui::glyph::Mark;
use ui::{face, menu, sheet, words};

use crate::app::{Editor, content_version};
use crate::findings::{self, Finding};
use crate::inbox::ChannelInbox;
use crate::keymap::EditorKey;
use crate::lists;
use crate::messages::MessageAction;
use crate::names::title_of_file;
use crate::output_log::OutputLine;
use crate::project::history::{EditHistory, StepVersion};
use crate::project::{EditRefusal, PlayableCheck, ProjectFiles, problem_place};
use crate::tabs::{page_in_front, shown_path};
use crate::try_this::{self, CantTry, KnownTry};

const SERVER: &str = "game-server";
const CLIENT: &str = "game-client";
const READY_WITHIN: Duration = Duration::from_secs(30);
/// The account the play-test's client signs in as.
const PLAYER: &str = "play-test";
const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[derive(Default)]
pub struct PlayTest {
    pub running: Option<RunningPlayTest>,
    /// What the last play was asked for, by the names of the game it was asked of.
    last_from: PlayFrom,
    /// The folder of the game's server and client: that of the editor where none is given.
    pub programs: Option<PathBuf>,
    /// Whether the last play ended with its server gone, and who was played with it.
    lost: bool,
    /// Whether the thing whose page is in front can be tried.
    pub(crate) known_try: Option<KnownTry>,
}

/// What a play begins from.
#[derive(Clone, Default)]
enum PlayFrom {
    /// The start of who is played.
    #[default]
    Start,
    Place(PlayStart),
    /// The nearest ground to stand on.
    Near(PlayStart),
    /// Ready to try the thing at the path.
    Thing(String),
}

/// A place a play starts at, written by the paths of the game it was picked in, which any later
/// load of the game reads.
#[derive(Clone)]
struct PlayStart(String);

impl PlayFrom {
    fn picked(editor: &Editor, place: Option<Place>) -> PlayFrom {
        PlayStart::picked(editor, place).map_or(PlayFrom::Start, PlayFrom::Place)
    }
}

impl PlayStart {
    fn picked(editor: &Editor, place: Option<Place>) -> Option<PlayStart> {
        let (content, place) = editor.loaded().zip(place)?;
        with_content(ContentScope::of(&content), || serde_json::to_string(&place))
            .0
            .ok()
            .map(PlayStart)
    }

    fn in_game(&self, content: &Content) -> Result<Place, String> {
        with_content(ContentScope::of(content), || serde_json::from_str(&self.0))
            .0
            .map_err(|error| error.to_string())
    }
}

enum PlayFailure {
    NotStarted(String, Vec<MessageAction>),
    Stopped(String),
}

pub struct RunningPlayTest {
    phase: Phase,
    started: Instant,
    begins: PlayBegins,
    hour: Option<HourOfDay>,
    on: PlayedGame,
    binaries: GameBinaries,
    server: Process,
    /// The folder the server saves into, gone with the play-test.
    _saves: TempDir,
    client: Option<Process>,
    lines: ChannelInbox<OutputLine>,
    sender: Sender<OutputLine>,
    ports: Option<ServerReady>,
    /// The play that starts once this one has stopped.
    next: Option<NextPlay>,
}

/// Who a play begins with, as its server is asked for them.
struct PlayBegins {
    /// The character as it stood in the play before, for one that goes on from it.
    carried: Option<String>,
    /// The character as it is picked to be played.
    fresh: String,
    /// What the designer is told once it is played.
    said: Option<String>,
}

/// The game as a play of it started on.
pub struct PlayedGame {
    names: Arc<GameNames>,
    hashes: FileHashes,
    files: ProjectFiles,
    steps: BTreeSet<StepVersion>,
    /// How many edits it lacked at a revision of the files and of the history.
    lacked: Mutex<Option<(u64, u64, usize)>>,
}

struct NextPlay {
    begins: PlayBegins,
    /// The hour its day begins at, where that isn't the game's own.
    hour: Option<HourOfDay>,
    on: PlayedGame,
    binaries: GameBinaries,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Playing,
    Stopping,
}

struct Process {
    child: Box<dyn ChildWrapper>,
    stdin: Option<ChildStdin>,
    exited: Option<ExitStatus>,
}

impl Process {
    /// Asks it to stop as it does when whoever started it is gone, what it holds saved first.
    fn close(&mut self) {
        self.stdin = None;
    }

    fn kill(&mut self) {
        self.stdin = None;
        let _ = self.child.start_kill();
    }
}

pub struct GameBinaries {
    pub folder: PathBuf,
    pub server: Result<BuildInfo, String>,
    pub client: Result<BuildInfo, String>,
}

impl GameBinaries {
    fn in_folder(folder: PathBuf) -> GameBinaries {
        GameBinaries {
            server: build_info(&folder.join(SERVER)),
            client: build_info(&folder.join(CLIENT)),
            folder,
        }
    }

    /// Why a play-test can't run on them, if it can't: the client joins only a server of its own
    /// build, and both must read the rows this editor writes, which its content version tells.
    pub fn problem(&self, content_version: &str) -> Option<String> {
        let folder = self.folder.display();
        let (server, client) = match (&self.server, &self.client) {
            (Err(error), _) => return Some(format!("{SERVER} is {error} in {folder}.")),
            (_, Err(error)) => return Some(format!("{CLIENT} is {error} in {folder}.")),
            (Ok(server), Ok(client)) => (server, client),
        };
        if server.build != client.build {
            return Some(format!(
                "{SERVER} and {CLIENT} in {folder} are different builds."
            ));
        }
        [(SERVER, server), (CLIENT, client)]
            .into_iter()
            .find(|(_, info)| info.content_version != content_version)
            .map(|(name, _)| {
                format!("{name} in {folder} is of a different content version than the editor.")
            })
    }
}

pub struct TestCharacter {
    pub key: String,
    pub level: u32,
    pub area: String,
}

impl RunningPlayTest {
    /// Has both programs stop: the server once it has saved, unless it was asked to before, and the
    /// client, which has nothing to save, at once.
    fn stop(&mut self) {
        if self.phase == Phase::Stopping {
            self.server.kill();
        } else {
            self.server.close();
        }
        self.phase = Phase::Stopping;
        if let Some(client) = &mut self.client {
            client.kill();
        }
    }

    fn processes(&mut self) -> impl Iterator<Item = &mut Process> {
        [Some(&mut self.server), self.client.as_mut()]
            .into_iter()
            .flatten()
    }

    pub(crate) fn told(&self) -> EditorPlay {
        match self.phase {
            Phase::Starting => EditorPlay::Starting,
            Phase::Playing => EditorPlay::Playing,
            Phase::Stopping if self.next.is_some() => EditorPlay::Starting,
            Phase::Stopping => EditorPlay::Stopping,
        }
    }
}

pub fn poll(editor: &mut Editor) {
    let Some(running) = editor.play.running.as_mut() else {
        return;
    };
    for line in running.lines.drain() {
        if line.tag == SERVER
            && running.ports.is_none()
            && let Some(ports) = ready_ports(&line.text)
        {
            running.ports = Some(ports);
        }
        editor.output.say(line.tag, line.text);
    }
    for process in running.processes() {
        if process.exited.is_none()
            && let Ok(Some(status)) = process.child.try_wait()
        {
            process.exited = Some(status);
        }
    }
    let server_exit = running.server.exited;
    let client_exit = running.client.as_ref().and_then(|client| client.exited);
    match running.phase {
        Phase::Stopping => {
            if server_exit.is_some() && client_exit.is_some() == running.client.is_some() {
                stopped(editor);
            }
        }
        Phase::Starting => {
            if let Some(status) = server_exit {
                fail(
                    editor,
                    PlayFailure::Stopped(format!(
                        "{} before it was ready.",
                        how_it_ended(SERVER, status)
                    )),
                );
            } else if let Some(ports) = running.ports {
                if let Err(reason) = join(editor, ports) {
                    fail(editor, PlayFailure::Stopped(reason));
                }
            } else if running.started.elapsed() > READY_WITHIN {
                fail(
                    editor,
                    PlayFailure::Stopped(format!(
                        "no ready line from {SERVER} in {} s.",
                        READY_WITHIN.as_secs()
                    )),
                );
            }
        }
        Phase::Playing => match (client_exit, server_exit) {
            (_, Some(status)) => {
                editor.play.lost = true;
                fail(
                    editor,
                    PlayFailure::Stopped(format!("{}.", how_it_ended(SERVER, status))),
                );
            }
            (Some(status), None) if status.success() => {
                editor.output.say("editor", "the game's window was closed");
                stop(editor);
            }
            (Some(status), None) => fail(
                editor,
                PlayFailure::Stopped(format!("{}.", how_it_ended(CLIENT, status))),
            ),
            (None, None) => {}
        },
    }
}

fn how_it_ended(program: &str, status: ExitStatus) -> String {
    match status.code() {
        Some(0) => format!("{program} ended"),
        Some(code) => format!("{program} ended with code {code}"),
        None => format!("{program} crashed or was ended by another program"),
    }
}

/// Lets go of the play whose programs have both ended, and starts the one that follows it.
fn stopped(editor: &mut Editor) {
    let Some(running) = editor.play.running.take() else {
        return;
    };
    for line in running.lines.drain() {
        editor.output.say(line.tag, line.text);
    }
    if let Some(status) = running.server.exited {
        editor.output.say("editor", how_it_ended(SERVER, status));
    }
    if running.client.is_some() {
        editor.output.say("editor", format!("stopped {CLIENT}"));
    }
    if let Some(next) = running.next {
        launch(editor, next);
    }
}

/// Hands the server that is ready the character it is to be played as, and starts the client that
/// joins as it.
fn join(editor: &mut Editor, ports: ServerReady) -> Result<(), String> {
    let Some(running) = editor.play.running.as_mut() else {
        return Ok(());
    };
    let refused = running
        .begins
        .carried
        .take()
        .map(|carried| post_character(ports.http, &carried));
    if let Some(Err(reason)) = &refused {
        running.begins.said = Some(format!(
            "The character couldn't be taken over, so play begins afresh: {reason}"
        ));
    }
    if !matches!(refused, Some(Ok(()))) {
        post_character(ports.http, &running.begins.fresh)
            .map_err(|reason| format!("the server refused the test character: {reason}"))?;
    }
    let profile = editor.user.profiles_dir().join("play-test");
    let client = spawn_client(
        &running.binaries.folder,
        &profile,
        ports,
        running.sender.clone(),
    )
    .map_err(|error| format!("{CLIENT} did not start: {error}"))?;
    running.client = Some(client);
    running.phase = Phase::Playing;
    if let Some(said) = running.begins.said.take() {
        editor.tell(said);
    }
    Ok(())
}

/// Plays the game as its files are, from `start`, where that is given, in place of the start of
/// who is played. A play under way starts again, who is played standing where they stood.
pub fn start(editor: &mut Editor, start: Option<Place>) {
    let start = PlayFrom::picked(editor, start);
    begin(editor, start, PlayedBy::Same);
}

/// Plays as the test character at `path`, or as a new character of the first class.
pub(crate) fn play_as(editor: &mut Editor, path: Option<String>, place: Option<Place>) {
    if let Some(path) = &path {
        let used = &mut editor.form.last_used;
        used.used(TestCharacterDef::TABLE, path);
    }
    editor.remember(|game| game.play_as = path);
    let start = PlayFrom::picked(editor, place);
    begin(editor, start, PlayedBy::Picked);
}

/// Plays as whoever is picked, made ready to try the thing at `path`: nothing of it is written.
pub(crate) fn try_out(editor: &mut Editor, path: &str) {
    begin(editor, PlayFrom::Thing(path.to_owned()), PlayedBy::Picked);
}

/// Plays as whoever is picked from the ground nearest `place`.
pub(crate) fn try_near(editor: &mut Editor, place: Place) {
    let near = PlayStart::picked(editor, Some(place)).map_or(PlayFrom::Start, PlayFrom::Near);
    begin(editor, near, PlayedBy::Picked);
}

/// Plays again as the last play was asked for.
pub(crate) fn again(editor: &mut Editor) {
    let from = editor.play.last_from.clone();
    begin(editor, from, PlayedBy::Same);
}

pub fn stop(editor: &mut Editor) {
    if let Some(running) = editor.play.running.as_mut() {
        editor.output.say("editor", "stopping the play-test");
        running.next = None;
        running.stop();
    }
}

/// Who a play is played as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayedBy {
    /// Whoever the play under way is played as, as they stand: the character picked, without one.
    Same,
    /// The character picked, from its own start.
    Picked,
}

fn begin(editor: &mut Editor, from: PlayFrom, by: PlayedBy) {
    if is_stopped(editor) {
        return;
    }
    editor.when_written("Getting the game ready", move |editor| {
        ready(editor, from, by)
    });
}

/// Whether something stops the game, telling what and opening it: nothing plays any of it then.
pub(crate) fn is_stopped(editor: &mut Editor) -> bool {
    let stopping = findings::stopping(editor);
    let Some(first) = stopping.first() else {
        return false;
    };
    let in_front = page_in_front(editor).and_then(|page| page.file());
    if in_front.as_deref() != Some(first.thing.as_str()) {
        findings::go_to(editor, first);
    }
    let said = stopped_by(first, stopping.len());
    editor.tell_with(said, true, vec![MessageAction::ShowProblems]);
    true
}

/// Why the game can't start: the `first` thing that stops it with what it needs, and how many of
/// the `count` that do are more.
fn stopped_by(first: &Finding, count: usize) -> String {
    let first = first.sentence();
    match count - 1 {
        0 => format!("The game doesn't start: {first}"),
        more => format!(
            "The game doesn't start: {first}, and {} the game too",
            match more {
                1 => "one more thing stops".to_owned(),
                more => format!("{more} more things stop"),
            }
        ),
    }
}

/// Starts playing from what `from` says once the game is found whole enough to be played, the editor
/// waiting for that.
fn ready(editor: &mut Editor, from: PlayFrom, by: PlayedBy) {
    let Some(project) = &editor.project else {
        return;
    };
    if let Some(refusal) = project.unwritten() {
        let reason = format!("{} can't be written: {}", refusal.file, refusal.reason);
        fail(editor, PlayFailure::NotStarted(reason, Vec::new()));
        return;
    }
    let asked = PlayAsked {
        check: project.playable(),
        files: project.files.clone(),
        history: project.history.clone(),
        folder: editor.play.programs.clone().unwrap_or_else(next_to_editor),
        character: current_character(editor),
        from: from.clone(),
        standing: editor
            .play
            .running
            .as_ref()
            .filter(|running| by == PlayedBy::Same && running.phase == Phase::Playing)
            .and_then(|running| {
                Some(StandingPlay {
                    http: running.ports?.http,
                    names: running.on.names.clone(),
                    hour: running.hour,
                })
            }),
        lost: editor.play.lost,
    };
    editor.play.last_from = from;
    editor.run_busy(
        "Checking the game can be played",
        move |_| asked.ready(),
        |editor, ready| match ready {
            Ok(next) => match editor.play.running.as_mut() {
                Some(running) => {
                    if running.phase != Phase::Stopping {
                        running.stop();
                    }
                    running.next = Some(next);
                }
                None => launch(editor, next),
            },
            Err(NotReady::Otherwise(reason)) => {
                fail(editor, PlayFailure::NotStarted(reason, Vec::new()));
            }
            Err(NotReady::Untried(why)) => {
                let said = editor.project.as_ref().map(|project| why.said(project));
                let reason = said.unwrap_or_default();
                fail(editor, PlayFailure::NotStarted(reason, Vec::new()));
            }
            Err(NotReady::Game(report)) => not_playable(editor, &report),
        },
    );
}

/// A play asked for, worked out off the frame.
struct PlayAsked {
    check: PlayableCheck,
    files: ProjectFiles,
    history: EditHistory,
    folder: PathBuf,
    character: Option<String>,
    from: PlayFrom,
    standing: Option<StandingPlay>,
    lost: bool,
}

/// The play under way, which another goes on from.
struct StandingPlay {
    /// Where it answers how its character stands.
    http: u16,
    /// What its game calls things.
    names: Arc<GameNames>,
    /// The hour its day began at, where that wasn't the game's own.
    hour: Option<HourOfDay>,
}

enum NotReady {
    /// What is wrong with the game.
    Game(LoadReport),
    /// Why the thing to try can't be.
    Untried(CantTry),
    Otherwise(String),
}

impl PlayAsked {
    fn ready(self) -> Result<NextPlay, NotReady> {
        let binaries = GameBinaries::in_folder(self.folder);
        if let Some(problem) = binaries.problem(content_version()) {
            return Err(NotReady::Otherwise(problem));
        }
        let content = self.check.run().map_err(NotReady::Game)?;
        let fresh = picked(&content, self.character.as_deref()).map_err(NotReady::Otherwise)?;
        let mut hour = self.standing.as_ref().and_then(|standing| standing.hour);
        let mut later = None;
        let (fresh, start) = match self.from {
            PlayFrom::Start => (fresh, None),
            PlayFrom::Place(place) => {
                let start = place.in_game(&content).map_err(NotReady::Otherwise)?;
                (fresh, Some(start))
            }
            PlayFrom::Near(place) => {
                let place = place.in_game(&content).map_err(NotReady::Otherwise)?;
                let near = try_this::stand_near(&content, place)
                    .ok_or_else(|| NotReady::Otherwise("there is no ground to stand on".into()))?;
                (fresh, Some(near))
            }
            PlayFrom::Thing(path) => {
                let tried = try_this::tried(&content, &path, fresh);
                let trying = tried.map_err(NotReady::Untried)?;
                hour = trying.hour;
                later = try_this::said_of_hour(&content, &trying);
                (trying.character, trying.start)
            }
        };
        let mut begins = PlayBegins {
            carried: None,
            fresh: written(&content, fresh, start).map_err(NotReady::Otherwise)?,
            said: self
                .lost
                .then(|| "The last play ended with its server, so this one begins afresh".into()),
        };
        if let Some(StandingPlay { http, names, .. }) = self.standing {
            let carried = standing_character(http, &names, &content).and_then(|carried| {
                Ok((
                    said_of(&carried),
                    written(&content, carried.character, start)?,
                ))
            });
            match carried {
                Ok((said, character)) => {
                    begins.said = said;
                    begins.carried = Some(character);
                }
                Err(reason) => {
                    begins.said = Some(format!(
                        "The game didn't tell how the character stands, so play begins afresh: \
                         {reason}"
                    ));
                }
            }
        }
        let said: Vec<String> = later.into_iter().chain(begins.said).collect();
        begins.said = (!said.is_empty()).then(|| said.join(" · "));
        Ok(NextPlay {
            begins,
            hour,
            on: PlayedGame::of(&content, self.files, &self.history),
            binaries,
        })
    }
}

/// The test character at `path` in the game, or a new character of its first class.
pub(crate) fn picked(content: &Content, path: Option<&str>) -> Result<TestCharacterDef, String> {
    if let Some(path) = path {
        return content
            .by_path::<TestCharacterDef>(path)
            .map(|character| character.get(content).clone())
            .ok_or_else(|| format!("no test character {path}"));
    }
    let class = content
        .ids::<ClassDef>()
        .next()
        .ok_or("the game has no class to play as")?;
    Ok(TestCharacterDef::beginning(content, class))
}

fn written(
    content: &Content,
    test_character: TestCharacterDef,
    start: Option<Place>,
) -> Result<String, String> {
    let request = TestCharacterRequest {
        test_character,
        start,
    };
    with_content(ContentScope::of(content), || {
        serde_json::to_string(&request)
    })
    .0
    .map_err(|error| error.to_string())
}

/// What the designer is told of a character carried over from one play to the next, when it isn't
/// all as it stood.
fn said_of(carried: &CarriedCharacter) -> Option<String> {
    let mut said = Vec::new();
    if let Some(area) = &carried.inside {
        said.push(format!(
            "{} ended with the last play, so you stand at the way out of it",
            area
        ));
    }
    if !carried.left_out.is_empty() {
        said.push(format!(
            "Left out, having no place in the game any more: {}",
            words::join_and(&carried.left_out)
        ));
    }
    (!said.is_empty()).then(|| said.join(" · "))
}

fn not_playable(editor: &mut Editor, report: &LoadReport) {
    for error in &report.errors {
        editor.output.say(
            "editor",
            format!(
                "{}: {}",
                problem_place(&error.file, error.at.pointer()),
                error.problem
            ),
        );
    }
    let first = EditRefusal::of(report);
    let thing = editor.name_of(&first.file);
    let more = match report.errors.len() {
        0 | 1 => String::new(),
        count => format!(", and {} more", count - 1),
    };
    fail(
        editor,
        PlayFailure::NotStarted(
            format!("{thing}: {}{more}", first.sentence()),
            vec![MessageAction::ShowProblems],
        ),
    );
}

fn launch(editor: &mut Editor, next: NextPlay) {
    let Some(project) = &editor.project else {
        return;
    };
    let folder = project.root.clone();
    let NextPlay {
        begins,
        hour,
        on,
        binaries,
    } = next;
    let (sender, lines) = channel();
    editor.output.say(
        "editor",
        format!("starting {}", binaries.folder.join(SERVER).display()),
    );
    let started = tempfile::tempdir().and_then(|saves| {
        Ok((
            spawn_server(
                &binaries.folder,
                (&folder, hour),
                saves.path(),
                sender.clone(),
            )?,
            saves,
        ))
    });
    let (server, saves) = match started {
        Ok(started) => started,
        Err(error) => {
            let reason = format!("{SERVER} did not start: {error}");
            fail(editor, PlayFailure::NotStarted(reason, Vec::new()));
            return;
        }
    };
    editor.play.lost = false;
    editor.play.running = Some(RunningPlayTest {
        phase: Phase::Starting,
        started: Instant::now(),
        begins,
        hour,
        on,
        binaries,
        server,
        _saves: saves,
        client: None,
        lines: ChannelInbox::new(lines),
        sender,
        ports: None,
        next: None,
    });
}

/// *Play*, or what a play under way offers, laid from the right.
pub(crate) fn controls(editor: &mut Editor, ui: &mut Ui) {
    if let Some(running) = &editor.play.running {
        let (said, look) = match running.phase {
            Phase::Starting => ("Starting…", Pill::Gold),
            Phase::Playing => ("Playing", Pill::Verdigris),
            Phase::Stopping if running.next.is_some() => ("Restarting…", Pill::Gold),
            Phase::Stopping => ("Stopping…", Pill::Gold),
        };
        let stopping = running.phase == Phase::Stopping;
        let edits = edits_not_played(editor);
        let restart = match edits {
            0 => "Restart".to_owned(),
            edits => format!("Restart · {} not in it yet", words::counted(edits, "edit")),
        };
        controls::pill(ui, said, look);
        if controls::keyed(ui, &restart, None, !stopping)
            .on_hover_text(format!(
                "Start again with every edit, the same character standing where they stood ({})",
                EditorKey::PlayFromStart.name()
            ))
            .clicked()
        {
            start(editor, None);
        }
        let who = controls::tool(ui, Mark::CaretDown, WHO, !stopping);
        if controls::marked_danger(ui, Mark::Stop, "Stop")
            .on_hover_text(format!("Stop playing ({})", EditorKey::StopPlay.name()))
            .clicked()
        {
            stop(editor);
        }
        play_as_menu(editor, &who);
        return;
    }
    let (play, who) = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let play = controls::marked_primary(ui, Mark::Play, "Play").on_hover_text(format!(
                "Play as {} ({})",
                played_name(editor),
                EditorKey::PlayFromStart.name()
            ));
            let who = controls::tool(ui, Mark::CaretDown, WHO, true);
            (play, who)
        })
        .inner;
    if play.clicked() {
        start(editor, None);
    }
    play_as_menu(editor, &who);
}

const WHO: &str = "Who to play as";
const MENU: f32 = 280.0;
const MENU_TALLEST: f32 = 420.0;

/// What was picked of who to play as.
enum PlayAs {
    FirstClass,
    Character(String),
    New,
}

/// The list *Play*'s arrow `opener` opens: the first class at the game's start, the test
/// characters played as last, all of them once asked for, and what makes one more.
fn play_as_menu(editor: &mut Editor, opener: &egui::Response) {
    let all = opener.id.with("all characters");
    let shown = egui::Popup::menu(opener)
        .width(MENU)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let picked = who_to_play_as(editor, ui, all);
            if picked.is_some() {
                ui.close();
            }
            picked
        });
    let Some(shown) = shown else {
        opener.ctx.data_mut(|data| data.remove::<bool>(all));
        return;
    };
    match shown.inner {
        Some(PlayAs::FirstClass) => play_as(editor, None, None),
        Some(PlayAs::Character(path)) => play_as(editor, Some(path), None),
        Some(PlayAs::New) => lists::new_file(editor, TestCharacterDef::TABLE),
        None => {}
    }
}

fn who_to_play_as(editor: &Editor, ui: &mut Ui, all: egui::Id) -> Option<PlayAs> {
    let current = current_character(editor);
    let characters = test_characters(editor);
    let mut picked = None;
    sheet::section(ui, "Play as");
    let first = egui::Button::selectable(current.is_none(), first_class(editor))
        .right_text(face::small_faint("level 1"));
    let first = ui.add(first);
    if first
        .on_hover_text("A new character, where the game starts them")
        .clicked()
    {
        picked = Some(PlayAs::FirstClass);
    }
    let shows_all = ui.data(|data| data.get_temp(all)).unwrap_or(false);
    let used = editor.form.last_used.of(TestCharacterDef::TABLE);
    let last: Vec<&TestCharacter> = if shows_all {
        characters.iter().collect()
    } else {
        let found = used.iter();
        found
            .filter_map(|path| characters.iter().find(|known| known.key == *path))
            .collect()
    };
    if !last.is_empty() {
        let title = if shows_all {
            "All of them"
        } else {
            "Used last"
        };
        sheet::section(ui, title);
        let rows = egui::ScrollArea::vertical().max_height(MENU_TALLEST);
        rows.show(ui, |ui| {
            for character in last {
                let row = egui::Button::selectable(
                    current.as_ref() == Some(&character.key),
                    title_of_file(&character.key),
                )
                .right_text(face::small_faint(format!("level {}", character.level)));
                let starts = format!("Starts in {}", shown_path(&character.area));
                if ui.add(row).on_hover_text(starts).clicked() {
                    picked = Some(PlayAs::Character(character.key.clone()));
                }
            }
        });
    }
    ui.separator();
    if !shows_all && !characters.is_empty() {
        let label = format!("All {}…", characters.len());
        if menu::entry(ui, label).clicked() {
            ui.data_mut(|data| data.insert_temp(all, true));
        }
    }
    if menu::entry(ui, "+ New test character").clicked() {
        picked = Some(PlayAs::New);
    }
    picked
}

/// How many edits the game being played lacks: those that brought its files from how it started on
/// them to how they are, whether made or taken back since.
pub(crate) fn edits_not_played(editor: &Editor) -> usize {
    let (Some(running), Some(project)) = (&editor.play.running, &editor.project) else {
        return 0;
    };
    running.on.lacks(&project.files, &project.history)
}

impl PlayedGame {
    /// The game `content` was loaded from: its `files`, brought to how they are by `history`.
    pub fn of(content: &Content, files: ProjectFiles, history: &EditHistory) -> PlayedGame {
        PlayedGame {
            names: Arc::new(GameNames::of(content)),
            hashes: FileHashes(content.built::<FileHashes>().0.clone()),
            files,
            steps: versions(history),
            lacked: Mutex::default(),
        }
    }

    /// How many edits brought the files to how `files` are, by the steps of `history`.
    pub fn lacks(&self, files: &ProjectFiles, history: &EditHistory) -> usize {
        let at = (files.revision(), history.revision());
        let mut lacked = self.lacked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((files, history, count)) = *lacked
            && (files, history) == at
        {
            return count;
        }
        let count = self.count(files, history);
        *lacked = Some((at.0, at.1, count));
        count
    }

    fn count(&self, files: &ProjectFiles, history: &EditHistory) -> usize {
        let mut unexplained: BTreeSet<String> = files
            .changed_since(&self.files)
            .into_iter()
            .filter(|file| self.differs(files, file))
            .collect();
        let differing = unexplained.clone();
        let standing = versions(history);
        let edits: Vec<_> = history
            .steps()
            .iter()
            .filter(|step| {
                standing.contains(&step.version) != self.steps.contains(&step.version)
                    && step.touches(&differing)
            })
            .collect();
        unexplained.retain(|file| {
            let file = BTreeSet::from([file.clone()]);
            !edits.iter().any(|step| step.touches(&file))
        });
        // What another program changed, or a step no longer kept took back, shows in the files
        // alone.
        edits.len() + usize::from(!unexplained.is_empty())
    }

    fn differs(&self, files: &ProjectFiles, file: &str) -> bool {
        if files.contains(file)
            && self.files.contains(file)
            && files.same_as(file) == self.files.same_as(file)
        {
            return false;
        }
        // A file the game doesn't read, such as a note, is none of those its content was hashed by.
        let played = self.hashes.0.get(file).map(|hash| hash.hash.clone());
        let played = played.or_else(|| self.files.hash_of(file));
        played.is_none() || played != files.hash_of(file)
    }
}

/// The steps of `history` that stand.
fn versions(history: &EditHistory) -> BTreeSet<StepVersion> {
    let standing = history.standing().iter();
    standing.map(|step| step.version).collect()
}

pub(crate) fn save_output(editor: &Editor) {
    if let Some(path) = rfd::FileDialog::new()
        .set_title("Save the output")
        .set_file_name("rift-editor-output.txt")
        .save_file()
    {
        let _ = std::fs::write(path, editor.output.text());
    }
}

pub fn test_characters(editor: &Editor) -> Vec<TestCharacter> {
    let Some(project) = editor.project.as_ref() else {
        return Vec::new();
    };
    let content = project.content.clone();
    let reader = project.reader();
    let spawn_area = content.as_ref().map(|content| {
        content
            .built::<GameSettings>()
            .start
            .area
            .path(content)
            .to_owned()
    });
    let mut characters: Vec<TestCharacter> = project
        .files
        .paths_of(TestCharacterDef::TABLE)
        .iter()
        .filter_map(|file| {
            let key = file.as_str();
            let character = project.read::<TestCharacterDef>(key).ok()?;
            let level = content
                .as_ref()
                .and_then(|content| {
                    let class = match character.class {
                        Some(class) => content.by_path::<ClassDef>(reader.path_of(class)?)?,
                        None => content.built::<GameSettings>().player.first_class(),
                    };
                    Some(class.get(content).level_at(character.xp))
                })
                .unwrap_or(0);
            let area = match &character.start {
                Some(place) => reader.path_of(place.area).unwrap_or("?").to_owned(),
                None => spawn_area
                    .clone()
                    .map(|area| format!("the game's start · {area}"))
                    .unwrap_or_else(|| "the game's start".to_owned()),
            };
            Some(TestCharacter {
                key: key.to_owned(),
                level,
                area,
            })
        })
        .collect();
    characters.sort_by(|a, b| a.key.cmp(&b.key));
    characters
}

/// The test character picked to play as: none where that is a new character of the first class.
pub(crate) fn current_character(editor: &Editor) -> Option<String> {
    let project = editor.project.as_ref()?;
    let picked = editor.remembered()?.play_as.as_ref()?;
    project
        .files
        .index()
        .is_content(picked)
        .then(|| picked.clone())
}

/// The body of who *Play* plays as.
pub(crate) fn played_body(editor: &Editor, content: &Content) -> String {
    let character = current_character(editor)
        .and_then(|path| content.by_path::<TestCharacterDef>(&path))
        .map(|character| character.get(content));
    let look = match character {
        Some(character) => character.look(content),
        None => {
            let settings = content.built::<GameSettings>();
            &settings.player.first_class().get(content).look
        }
    };
    look.resolve(content).body.path(content).to_owned()
}

/// Who *Play* plays as, in words.
pub(crate) fn played_name(editor: &Editor) -> String {
    current_character(editor).map_or_else(
        || format!("a new {}", first_class(editor)),
        |character| title_of_file(&character),
    )
}

fn first_class(editor: &Editor) -> String {
    let content = editor.loaded();
    content
        .and_then(|content| {
            let class = content.ids::<ClassDef>().next()?;
            Some(class.get(&content).name.clone())
        })
        .unwrap_or_else(|| "character".to_owned())
}

fn next_to_editor() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn build_info(binary: &Path) -> Result<BuildInfo, String> {
    if !binary.exists() {
        return Err("missing".to_owned());
    }
    let output = Command::new(binary)
        .arg(BUILD_INFO_FLAG)
        .output()
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(text.trim()).map_err(|_| "no build line".to_owned())
}

fn spawn_server(
    binaries: &Path,
    (folder, hour): (&Path, Option<HourOfDay>),
    saves: &Path,
    sender: Sender<OutputLine>,
) -> io::Result<Process> {
    let config = ServerConfig {
        hour,
        ..ServerConfig::local(folder.to_path_buf(), saves)
    };
    let mut command = Command::new(binaries.join(SERVER));
    command.envs(launch::env_of(SERVER_ENV_PREFIX, &config));
    spawn(command, SERVER, sender)
}

fn spawn_client(
    binaries: &Path,
    profile: &Path,
    ports: ServerReady,
    sender: Sender<OutputLine>,
) -> io::Result<Process> {
    std::fs::create_dir_all(profile)?;
    let config = ClientConfig {
        game_server_url: format!("http://{LOCALHOST}:{}", ports.http),
        auth: launch::AuthMode::Fake,
        access_token: Some(fake_token(PLAYER)),
        profile_dir: profile.to_path_buf(),
        strict_settings: false,
        exit_on_stdin_eof: true,
        probe: None,
        releases_url: None,
        updated_from: None,
        derived_most: launch::LOCAL_DERIVED_MOST,
    };
    let mut command = Command::new(binaries.join(CLIENT));
    command.envs(launch::env_of(CLIENT_ENV_PREFIX, &config));
    spawn(command, CLIENT, sender)
}

fn spawn(
    mut command: Command,
    tag: &'static str,
    sender: Sender<OutputLine>,
) -> io::Result<Process> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut wrap = CommandWrap::from(command);
    as_one(&mut wrap);
    let mut child = wrap.spawn()?;
    let stdin = child.stdin().take();
    if let Some(stdout) = child.stdout().take() {
        forward(stdout, tag, sender.clone());
    }
    if let Some(stderr) = child.stderr().take() {
        forward(stderr, tag, sender);
    }
    Ok(Process {
        child,
        stdin,
        exited: None,
    })
}

fn forward(output: impl Read + Send + 'static, tag: &'static str, sender: Sender<OutputLine>) {
    work::service(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let _ = sender.send(OutputLine {
                tag,
                text: plain(&line),
            });
        }
    });
}

fn ready_ports(line: &str) -> Option<ServerReady> {
    serde_json::from_str::<ReadyLine>(line.trim())
        .ok()
        .map(|line| line.ready)
}

/// Asks the server at `http` for the character played on it, as `names` names what it has, and
/// takes it over to `content`.
fn standing_character(
    http: u16,
    names: &GameNames,
    content: &Content,
) -> Result<CarriedCharacter, String> {
    let request = ureq::get(test_character_url(http)).header("Authorization", fake_token(PLAYER));
    let answer = request
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(READY_WITHIN))
        .build()
        .call();
    let body = answered(answer)?;
    StandingCharacter::read(&body, names)
        .map_err(|error| error.to_string())?
        .carried(names, content)
}

fn post_character(http: u16, body: &str) -> Result<(), String> {
    let request = ureq::post(test_character_url(http)).header("Authorization", fake_token(PLAYER));
    let answer = request
        .config()
        .http_status_as_error(false)
        .build()
        .send(body.as_bytes());
    answered(answer).map(|_| ())
}

fn test_character_url(http: u16) -> String {
    format!("http://{LOCALHOST}:{http}{TEST_CHARACTER_ROUTE}")
}

/// What the server answered, or why it refused.
fn answered(
    answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<String, String> {
    let mut answer = answer.map_err(|error| error.to_string())?;
    let body = answer
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    if answer.status().is_success() {
        Ok(body)
    } else if body.is_empty() {
        Err(answer.status().to_string())
    } else {
        Err(body)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.flush();
        }
        let _ = self.child.start_kill();
    }
}

// So that killing the process kills whatever it started too. process-wrap leaves the platform to its
// user: POSIX groups processes in a process group, Windows in a job object.
#[cfg(unix)]
fn as_one(wrap: &mut CommandWrap) {
    wrap.wrap(process_wrap::std::ProcessGroup::leader());
}

#[cfg(windows)]
fn as_one(wrap: &mut CommandWrap) {
    wrap.wrap(process_wrap::std::JobObject);
}

fn plain(line: &str) -> String {
    String::from_utf8_lossy(&strip_ansi_escapes::strip(line)).into_owned()
}

fn fail(editor: &mut Editor, failure: PlayFailure) {
    let (said, actions) = match failure {
        PlayFailure::NotStarted(reason, actions) => {
            let said = if editor.play.running.is_some() {
                "The game goes on without your edits"
            } else {
                "The game can't be played yet"
            };
            (format!("{said}: {reason}"), actions)
        }
        PlayFailure::Stopped(reason) => {
            if let Some(running) = editor.play.running.as_mut() {
                running.stop();
            }
            (
                format!("The game stopped: {reason}"),
                vec![MessageAction::ShowPlayLog, MessageAction::PlayAgain],
            )
        }
    };
    editor.tell_with(said, true, actions);
}

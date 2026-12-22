use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use ui::egui;
use ui::face;
use ui::menu;
use ui::sheet;
use ui::theme;
use ui::words;

use engine::core::content::{
    Content, ContentFile, ContentScope, LoadReport, version, with_content,
};
use engine::core::work::{self, WorkKind, WorkStep};
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::class::ClassDef;
use engine::systems::launch::{
    self, BUILD_INFO_FLAG, BuildInfo, CLIENT_ENV_PREFIX, ClientConfig, ReadyLine,
    SERVER_ENV_PREFIX, ServerConfig, ServerReady, TEST_CHARACTER_ROUTE, TestCharacterRequest,
    fake_token,
};
use engine::systems::player::snapshot::CharacterStart;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::probe::EditorPlay;
use process_wrap::std::{ChildWrapper, CommandWrap};
use tempfile::TempDir;
use ui::controls::{self, Pill};
use ui::egui::{RichText, Ui};
use ui::glyph::{self, Mark};

use crate::app::{Editor, content_version};
use crate::inbox::ChannelInbox;
use crate::keymap::EditorKey;
use crate::lists;
use crate::messages::MessageAction;
use crate::names::title_of_file;
use crate::output_log::OutputLine;
use crate::project::{EditRefusal, problem_place};
use crate::shell;
use crate::tabs::{EditorPage, shown_path};
use ui::input;

const SERVER: &str = "game-server";
const CLIENT: &str = "game-client";
const READY_WITHIN: Duration = Duration::from_secs(30);
const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[derive(Default)]
pub struct PlayTest {
    pub running: Option<RunningPlayTest>,
    pub character: Option<String>,
    pub last_start: Option<Place>,
    pub binaries: Option<GameBinaries>,
    pub checking: Option<ChannelInbox<GameBinaries>>,
}

enum PlayFailure {
    SaveFailed,
    NotStarted(String),
    Stopped(String),
}

impl PlayFailure {
    fn reason(&self) -> String {
        match self {
            PlayFailure::SaveFailed => {
                "saving failed, so the game would not hold your edits.".to_owned()
            }
            PlayFailure::NotStarted(reason) | PlayFailure::Stopped(reason) => reason.clone(),
        }
    }
}

pub struct RunningPlayTest {
    pub character: String,
    pub start: Option<Place>,
    pub history_at: usize,
    phase: Phase,
    started: Instant,
    server: Process,
    /// The folder the server saves into, gone with the play-test.
    _saves: TempDir,
    client: Option<Process>,
    lines: ChannelInbox<OutputLine>,
    sender: Sender<OutputLine>,
    ports: Option<ServerReady>,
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
    exited: Option<i32>,
}

#[derive(Clone)]
pub struct GameBinaries {
    pub folder: PathBuf,
    pub server: Result<BuildInfo, String>,
    pub client: Result<BuildInfo, String>,
}

impl GameBinaries {
    /// Why a play-test can't run on them, if it can't: the client joins only a server of its own
    /// build, and both must read the rows this editor writes, which its content version tells.
    pub fn problem(&self, content_version: &str) -> Option<String> {
        let (server, client) = match (&self.server, &self.client) {
            (Err(error), _) => return Some(format!("{SERVER} is {error} in this folder.")),
            (_, Err(error)) => return Some(format!("{CLIENT} is {error} in this folder.")),
            (Ok(server), Ok(client)) => (server, client),
        };
        if server.build != client.build {
            return Some(format!("{SERVER} and {CLIENT} are different builds."));
        }
        [(SERVER, server), (CLIENT, client)]
            .into_iter()
            .find(|(_, info)| info.content_version != content_version)
            .map(|(name, _)| format!("{name} is of a different content version than the editor."))
    }

    fn builds_agree(&self) -> bool {
        matches!(
            (&self.server, &self.client),
            (Ok(server), Ok(client)) if server.build == client.build
        )
    }

    fn named(&self) -> [(&'static str, &Result<BuildInfo, String>); 2] {
        [(SERVER, &self.server), (CLIENT, &self.client)]
    }
}

struct SpawnJob {
    ports: ServerReady,
    character: String,
    start: Option<Place>,
    sender: Sender<OutputLine>,
}

pub struct TestCharacter {
    pub key: String,
    pub level: u32,
    pub area: String,
}

impl RunningPlayTest {
    pub fn stop(&mut self) {
        self.phase = Phase::Stopping;
        if let Some(client) = &mut self.client {
            let _ = client.child.start_kill();
        }
        let _ = self.server.child.start_kill();
    }

    pub(crate) fn told(&self) -> EditorPlay {
        match self.phase {
            Phase::Starting => EditorPlay::Starting,
            Phase::Playing => EditorPlay::Playing,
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
    for process in [Some(&mut running.server), running.client.as_mut()]
        .into_iter()
        .flatten()
    {
        if process.exited.is_none()
            && let Ok(Some(status)) = process.child.try_wait()
        {
            process.exited = Some(status.code().unwrap_or(-1));
        }
    }
    let server_exit = running.server.exited;
    let client_exit = running.client.as_ref().and_then(|client| client.exited);
    let mut failure: Option<PlayFailure> = None;
    let mut done = false;
    let mut to_spawn: Option<SpawnJob> = None;
    match running.phase {
        Phase::Stopping => {
            if server_exit.is_some() && client_exit.is_some() == running.client.is_some() {
                done = true;
            }
        }
        Phase::Starting => {
            if let Some(code) = server_exit {
                failure = Some(PlayFailure::Stopped(format!(
                    "{SERVER} exited with code {code} before it was ready."
                )));
            } else if let Some(ports) = running.ports.filter(|_| running.client.is_none()) {
                to_spawn = Some(SpawnJob {
                    ports,
                    character: running.character.clone(),
                    start: running.start,
                    sender: running.sender.clone(),
                });
            } else if running.started.elapsed() > READY_WITHIN {
                failure = Some(PlayFailure::Stopped(format!(
                    "no ready line from {SERVER} in {} s.",
                    READY_WITHIN.as_secs()
                )));
            }
        }
        Phase::Playing => {
            if let Some(code) = client_exit {
                failure = Some(PlayFailure::Stopped(format!(
                    "{CLIENT} exited with code {code}. The server was stopped too."
                )));
            } else if let Some(code) = server_exit {
                failure = Some(PlayFailure::Stopped(format!(
                    "{SERVER} exited with code {code} during play. The client was stopped too."
                )));
            }
        }
    }
    if let Some(SpawnJob {
        ports,
        character,
        start,
        sender,
    }) = to_spawn
    {
        let content = editor
            .project
            .as_ref()
            .and_then(|project| project.content.clone());
        match hand_over(content.as_ref(), ports.http, &character, start) {
            Ok(()) => {
                editor.output.say(
                    "editor",
                    format!("test character {character} handed to the server, starting {CLIENT}"),
                );
                match spawn_client(editor, ports, &character, sender) {
                    Ok(process) => {
                        if let Some(running) = editor.play.running.as_mut() {
                            running.client = Some(process);
                            running.phase = Phase::Playing;
                        }
                    }
                    Err(error) => {
                        failure = Some(PlayFailure::Stopped(format!(
                            "{CLIENT} did not start: {error}"
                        )))
                    }
                }
            }
            Err(error) => {
                failure = Some(PlayFailure::Stopped(format!(
                    "the server refused the test character: {error}"
                )))
            }
        }
    }
    if let Some(failure) = failure {
        fail(editor, failure);
    }
    if done && let Some(running) = editor.play.running.take() {
        for line in running.lines.drain() {
            editor.output.say(line.tag, line.text);
        }
        editor.output.say(
            "editor",
            format!(
                "stopped {SERVER} (it exited with code {})",
                server_exit.unwrap_or(-1)
            ),
        );
        if let Some(code) = client_exit {
            editor.output.say(
                "editor",
                format!("stopped {CLIENT} (it exited with code {code})"),
            );
        }
    }
}

pub fn start(editor: &mut Editor, start: Option<Place>) {
    if editor.project.is_none() {
        return;
    }
    if editor.play.running.is_some() {
        editor.tell("The game is running: Restart puts your edits in it, Stop ends it");
        return;
    }
    let Some(character) = current_character(editor) else {
        editor.warn("There is no test character to play as: the arrow beside Play makes one");
        return;
    };
    let Some(binaries) =
        check_binaries(editor).filter(|binaries| binaries.problem(content_version()).is_none())
    else {
        editor.open_page(EditorPage::EditorSettings);
        return;
    };
    if !editor.has_unsaved() {
        check_playable(editor, start, character, binaries);
        return;
    }
    editor.save_then(move |editor, saved| {
        if saved {
            check_playable(editor, start, character, binaries);
        } else {
            fail(editor, PlayFailure::SaveFailed);
        }
    });
}

/// Starts playing as `character` from `start` on `binaries` once the game is found whole enough
/// to play, the editor waiting for it.
fn check_playable(
    editor: &mut Editor,
    start: Option<Place>,
    character: String,
    binaries: GameBinaries,
) {
    let Some(project) = &editor.project else {
        return;
    };
    let check = project.playable();
    editor.run_busy(
        "Checking the game can be played",
        move |_| check.run(),
        move |editor, unplayable| launch(editor, start, character, binaries, unplayable),
    );
}

fn launch(
    editor: &mut Editor,
    start: Option<Place>,
    character: String,
    binaries: GameBinaries,
    unplayable: Option<LoadReport>,
) {
    if let Some(report) = unplayable {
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
        fail(
            editor,
            PlayFailure::NotStarted(format!(
                "the game isn't whole yet: {}",
                EditRefusal::of(&report).sentence()
            )),
        );
        return;
    }
    editor.play.binaries = Some(binaries.clone());
    let folder = editor_folder(editor);
    let (sender, lines) = channel();
    editor.output.say(
        "editor",
        format!("starting {}", binaries.folder.join(SERVER).display()),
    );
    let started = tempfile::tempdir().and_then(|saves| {
        Ok((
            spawn_server(&binaries.folder, &folder, saves.path(), sender.clone())?,
            saves,
        ))
    });
    let (server, saves) = match started {
        Ok(started) => started,
        Err(error) => {
            fail(
                editor,
                PlayFailure::NotStarted(format!("{SERVER} did not start: {error}")),
            );
            return;
        }
    };
    editor.play.character = Some(character.clone());
    editor.settings.last_play = Some(character.clone());
    editor.play.last_start = start;
    editor.play.running = Some(RunningPlayTest {
        character,
        start,
        history_at: editor
            .project
            .as_ref()
            .map_or(0, |project| project.history.applied()),
        phase: Phase::Starting,
        started: Instant::now(),
        server,
        _saves: saves,
        client: None,
        lines: ChannelInbox::new(lines),
        sender,
        ports: None,
    });
}

pub fn stop(editor: &mut Editor) {
    if let Some(running) = editor.play.running.as_mut() {
        editor.output.say("editor", "stopping the play-test");
        running.stop();
    }
}

pub fn restart(editor: &mut Editor) {
    let from = editor.play.last_start;
    if let Some(mut running) = editor.play.running.take() {
        running.stop();
        let _ = running.server.child.wait();
        if let Some(client) = running.client.as_mut() {
            let _ = client.child.wait();
        }
        for line in running.lines.drain() {
            editor.output.say(line.tag, line.text);
        }
        editor.output.say("editor", "restarting the play-test");
    }
    start(editor, from);
}

/// *Play*, or what a play under way offers, laid from the right.
pub(crate) fn controls(editor: &mut Editor, ui: &mut Ui) {
    if let Some(running) = &editor.play.running {
        let (said, look) = match running.phase {
            Phase::Starting => ("Starting…", Pill::Gold),
            Phase::Playing => ("Playing", Pill::Verdigris),
            Phase::Stopping => ("Stopping…", Pill::Gold),
        };
        let stopping = running.phase == Phase::Stopping;
        let edits = edits_not_played(editor);
        let restart = match edits {
            0 => "Restart".to_owned(),
            edits => format!("Restart · {} not in it yet", words::counted(edits, "edit")),
        };
        if controls::marked_danger(ui, Mark::Stop, "Stop")
            .on_hover_text(format!("Stop playing ({})", EditorKey::StopPlay.name()))
            .clicked()
        {
            stop(editor);
        }
        if controls::keyed(ui, &restart, None, !stopping)
            .on_hover_text("Save, then start again as the same character")
            .clicked()
        {
            self::restart(editor);
        }
        controls::pill(ui, said, look);
        return;
    }
    let (play, arrow) = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let arrow = controls::tool(ui, Mark::CaretDown, "Who to play as", true);
            let play = controls::marked_primary(ui, Mark::Play, "Play").on_hover_text(format!(
                "Save, then play as the picked test character from its own start ({})",
                EditorKey::PlayFromStart.name()
            ));
            (play, arrow)
        })
        .inner;
    if play.clicked() {
        start(editor, None);
    }
    let mut picked = None;
    let mut edit = false;
    egui::Popup::menu(&arrow).width(280.0).show(|ui| {
        let current = current_character(editor);
        let characters = test_characters(editor);
        sheet::section(ui, "Play as");
        for character in characters {
            let row = egui::Button::selectable(
                current.as_ref() == Some(&character.key),
                title_of_file(&character.key),
            )
            .right_text(face::small_faint(format!("level {}", character.level)));
            let starts = format!("Starts in {}", shown_path(&character.area));
            if ui.add(row).on_hover_text(starts).clicked() {
                picked = Some(character.key);
            }
        }
        ui.separator();
        let label = if current.is_some() {
            "Edit the character…"
        } else {
            "New test character"
        };
        edit = menu::entry(ui, label).clicked();
        if edit {
            ui.close();
        }
    });
    if let Some(key) = picked {
        editor.play.character = Some(key.clone());
        editor.settings.last_play = Some(key);
        start(editor, None);
    }
    if edit {
        edit_test_characters(editor);
    }
}

/// How many edits the game being played was started without.
pub(crate) fn edits_not_played(editor: &Editor) -> usize {
    let (Some(running), Some(project)) = (&editor.play.running, &editor.project) else {
        return 0;
    };
    project.history.applied().saturating_sub(running.history_at)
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
            .initial_spawn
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
            let snapshot = project.read::<TestCharacterDef>(key).ok()?;
            let level = content
                .as_ref()
                .and_then(|content| {
                    let class = reader.path_of(snapshot.class)?;
                    let class = content.by_path::<ClassDef>(class)?;
                    Some(class.get(content).level_at(snapshot.xp))
                })
                .unwrap_or(0);
            let area = match &snapshot.start {
                CharacterStart::At(place) => reader.path_of(place.area).unwrap_or("?").to_owned(),
                CharacterStart::InitialSpawn(_) => spawn_area
                    .clone()
                    .map(|area| format!("the initial spawn · {area}"))
                    .unwrap_or_else(|| "the initial spawn".to_owned()),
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

/// Opens the picked test character, or makes one in the game folder when there is none.
pub(crate) fn edit_test_characters(editor: &mut Editor) {
    match current_character(editor) {
        Some(key) => editor.open_row(TestCharacterDef::TABLE, &key),
        None => lists::new_file(editor, "", TestCharacterDef::TABLE),
    }
}

pub(crate) fn current_character(editor: &Editor) -> Option<String> {
    let characters = test_characters(editor);
    editor
        .play
        .character
        .clone()
        .or_else(|| editor.settings.last_play.clone())
        .filter(|key| characters.iter().any(|character| character.key == *key))
        .or_else(|| characters.first().map(|character| character.key.clone()))
}

fn binaries_folder(editor: &Editor) -> PathBuf {
    editor
        .settings
        .binaries
        .clone()
        .unwrap_or_else(next_to_editor)
}

fn next_to_editor() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

// Starting a game binary for its build line takes long enough to feel as a freeze, so the check
// runs on a thread and answers `None` until it is done.
pub(crate) fn check_binaries(editor: &mut Editor) -> Option<GameBinaries> {
    let folder = binaries_folder(editor);
    if let Some(known) = editor
        .play
        .binaries
        .as_ref()
        .filter(|known| known.folder == folder)
    {
        return Some(known.clone());
    }
    if let Some(receiver) = &editor.play.checking {
        match receiver.try_recv() {
            Ok(binaries) if binaries.folder == folder => {
                editor.play.binaries = Some(binaries.clone());
                editor.play.checking = None;
                return Some(binaries);
            }
            Ok(_) | Err(TryRecvError::Disconnected) => editor.play.checking = None,
            Err(TryRecvError::Empty) => return None,
        }
    }
    let (sender, receiver) = channel();
    editor.work.thread(&CHECKING_BINARIES, move || {
        let _ = sender.send(GameBinaries {
            server: build_info(&folder.join(SERVER)),
            client: build_info(&folder.join(CLIENT)),
            folder,
        });
    });
    editor.play.checking = Some(ChannelInbox::new(receiver));
    None
}

static CHECKING_BINARIES: WorkKind =
    WorkKind::new("Checking the game's binaries", WorkStep::Loading);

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

/// Where the game's server and client are found, and whether they fit this editor and the game
/// open in it.
pub(crate) fn programs(editor: &mut Editor, ui: &mut Ui) {
    sheet::section(ui, "The game's programs");
    let checked = check_binaries(editor);
    let folder = binaries_folder(editor);
    let build = version::build();
    let content_version = content_version();
    let open_folder = editor.project.as_ref().map(|project| {
        project
            .content
            .as_ref()
            .map(|content| content.built::<GameSettings>().content_version.0.clone())
    });
    let problem = checked
        .as_ref()
        .and_then(|binaries| binaries.problem(content_version));
    if checked.is_none() {
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    let mut pick = false;
    let mut next_to = false;
    controls::form(ui, "programs", |ui| {
        ui.label("Folder");
        let response = input::boxed(ui, Some("pick…"), |ui| {
            ui.add(
                egui::Label::new(face::mono(shell::pretty_path(&folder)).size(13.0))
                    .truncate()
                    .sense(egui::Sense::click()),
            )
        });
        pick = response.clicked();
        ui.end_row();
        let holds = |content: &str| format!("content version {content}");
        program_row(
            ui,
            "editor",
            &format!("build {build}, {}", holds(content_version)),
            None,
        );
        match &checked {
            Some(binaries) => {
                for (name, info) in binaries.named() {
                    match info {
                        Ok(info) => program_row(
                            ui,
                            name,
                            &format!("build {}, {}", info.build, holds(&info.content_version)),
                            Some(
                                binaries.builds_agree() && info.content_version == content_version,
                            ),
                        ),
                        Err(error) => program_row(ui, name, error, Some(false)),
                    }
                }
            }
            None => {
                for name in [SERVER, CLIENT] {
                    program_row(ui, name, "checking…", None);
                }
            }
        }
        match &open_folder {
            Some(Some(version)) => program_row(
                ui,
                "the open game",
                &holds(version),
                Some(version == content_version),
            ),
            Some(None) => program_row(ui, "the open game", "does not load", None),
            None => {}
        }
    });
    ui.add_space(8.0);
    if let Some(problem) = problem {
        ui.horizontal_wrapped(|ui| {
            glyph::show(ui, Mark::Warning, 14.0, theme::DANGER);
            ui.label(RichText::new(problem).color(theme::DANGER).size(13.0));
        });
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if controls::button(ui, "Choose another folder…").clicked() {
            pick = true;
        }
        let own = editor.settings.binaries.is_none();
        next_to = controls::button_if(ui, !own, "Use the ones next to the editor").clicked();
    });
    if pick
        && let Some(folder) = rfd::FileDialog::new()
            .set_title("The folder holding game-server and game-client")
            .set_directory(&folder)
            .pick_folder()
    {
        editor.settings.binaries = Some(folder);
        editor.play.binaries = None;
        editor.save_settings();
    }
    if next_to {
        editor.settings.binaries = None;
        editor.play.binaries = None;
        editor.save_settings();
    }
}

/// What one of the programs, or the game they play, was built for, and whether that fits the
/// others.
fn program_row(ui: &mut Ui, name: &str, value: &str, fits: Option<bool>) {
    ui.label(name);
    ui.horizontal(|ui| {
        let color = if fits == Some(false) {
            theme::DANGER
        } else {
            theme::TEXT
        };
        ui.label(face::mono(value).size(13.0).color(color));
        let sign = match fits {
            Some(true) => Some((Mark::Check, theme::OK, "fits")),
            Some(false) => Some((Mark::Cross, theme::DANGER, "doesn't fit")),
            None => None,
        };
        if let Some((mark, color, word)) = sign {
            glyph::show(ui, mark, 14.0, color);
            ui.label(face::small_faint(word));
        }
    });
    ui.end_row();
}

fn editor_folder(editor: &Editor) -> PathBuf {
    editor
        .project
        .as_ref()
        .map(|project| project.root.clone())
        .unwrap_or_default()
}

fn spawn_server(
    binaries: &Path,
    folder: &Path,
    saves: &Path,
    sender: Sender<OutputLine>,
) -> io::Result<Process> {
    let config = ServerConfig::local(folder.to_path_buf(), saves);
    let mut command = Command::new(binaries.join(SERVER));
    command.envs(launch::env_of(SERVER_ENV_PREFIX, &config));
    spawn(command, SERVER, sender)
}

fn spawn_client(
    editor: &Editor,
    ports: ServerReady,
    character: &str,
    sender: Sender<OutputLine>,
) -> io::Result<Process> {
    let binaries = binaries_folder(editor);
    let profile = editor.user.profiles_dir().join("play-test");
    std::fs::create_dir_all(&profile)?;
    let config = ClientConfig {
        game_server_url: format!("http://{LOCALHOST}:{}", ports.http),
        auth: launch::AuthMode::Fake,
        access_token: Some(fake_token(character)),
        profile_dir: profile,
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

fn hand_over(
    content: Option<&Content>,
    http: u16,
    character: &str,
    start: Option<Place>,
) -> Result<(), String> {
    let content = content.ok_or("the game is not loaded")?;
    let played = content
        .by_path::<TestCharacterDef>(character)
        .ok_or_else(|| format!("no test character {character}"))?;
    let request = TestCharacterRequest {
        test_character: played.get(content).clone(),
        start,
    };
    let (body, _) = with_content(ContentScope::of(content), || {
        serde_json::to_string(&request)
    });
    let body = body.map_err(|error| error.to_string())?;
    let response = ureq::post(format!("http://{LOCALHOST}:{http}{TEST_CHARACTER_ROUTE}"))
        .header("Authorization", fake_token(character))
        .send(body.as_bytes());
    match response {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(code)) => Err(format!("status {code}")),
        Err(error) => Err(error.to_string()),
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
    let reason = failure.reason();
    let (said, actions) = match failure {
        PlayFailure::SaveFailed => ("The game was not started", vec![]),
        PlayFailure::NotStarted(_) => (
            "The game was not started",
            vec![MessageAction::ShowPlayLog, MessageAction::PlayAgain],
        ),
        PlayFailure::Stopped(_) => {
            if let Some(running) = editor.play.running.as_mut() {
                running.stop();
            }
            (
                "The game stopped",
                vec![MessageAction::ShowPlayLog, MessageAction::PlayAgain],
            )
        }
    };
    let said = format!("{said}: {reason}");
    editor.output.say("editor", said.clone());
    editor.tell_with(said, true, actions);
}

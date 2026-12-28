use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::content::{Content, version};
use crate::core::net::auth::TokenClaims;
use crate::core::store::RecordStoreAddress;
use crate::core::time::{TimeCourse, UnixMillis, UtcHour};
use crate::core::timeline::Timeline;
use crate::core::units::{Bytes, HourOfDay, Seconds};
use crate::core::work::OffFrame;
use crate::systems::GameSettings;
use crate::systems::area::{self, Place};
use crate::systems::area_instance;
use crate::systems::player::SpawnPolicy;
use crate::systems::player::snapshot::{JoinAs, JoinOrigin, start_of};
use crate::systems::player::standing::StandingCharacter;
use crate::systems::player::test_character::TestCharacterDef;
use crate::systems::staging::Staging;

pub const BUILD_INFO_FLAG: &str = "--build-info";
pub const SERVER_ENV_PREFIX: &str = "RIFT_GAME_SERVER_";
pub const CLIENT_ENV_PREFIX: &str = "RIFT_CLIENT_";
pub const LAUNCH_FILE: &str = "rift.env";
pub const TEST_CHARACTER_ROUTE: &str = "/test/character";
/// The histogram of how long the server takes to step every world one tick.
pub const TICK_METRIC: &str = "rift_tick_duration_seconds";

/// What a server on fake auth takes as an account's sign-in.
pub fn fake_token(account: &str) -> String {
    TokenClaims {
        sub: account.to_owned(),
        preferred_username: Some(account.to_owned()),
        ..TokenClaims::default()
    }
    .unsigned()
}

/// The JSON Schema of what a game server speaks to whoever runs it: the line it prints once
/// ready, and what its test routes take and answer.
pub fn server_schema() -> String {
    let schema = schemars::schema_for!(ServerProtocol);
    serde_json::to_string_pretty(&schema).expect("a serializable schema")
}

/// Everything a game server speaks to whoever runs it, for its schema.
#[derive(JsonSchema)]
pub struct ServerProtocol {
    pub ready: ReadyLine,
    pub test_character: TestCharacterRequest,
    pub standing_character: StandingCharacter,
    pub stage: Staging,
}

/// What a binary starts with: its environment, over the [`LAUNCH_FILE`] beside it.
pub struct LaunchSettings {
    folder: PathBuf,
    vars: BTreeMap<String, String>,
}

impl LaunchSettings {
    pub fn of_this_binary() -> LaunchSettings {
        let binary = std::env::current_exe().expect("the binary's own path");
        let folder = binary.parent().expect("the binary's folder");
        LaunchSettings::read(folder, std::env::vars())
    }

    pub fn read(
        folder: &Path,
        environment: impl IntoIterator<Item = (String, String)>,
    ) -> LaunchSettings {
        let file = folder.join(LAUNCH_FILE);
        let mut vars = BTreeMap::new();
        match dotenvy::from_path_iter(&file) {
            Ok(lines) => {
                for line in lines {
                    let (key, value) =
                        line.unwrap_or_else(|error| panic!("{}: {error}", file.display()));
                    vars.insert(key, value);
                }
            }
            Err(error) if error.not_found() => {}
            Err(error) => panic!("{}: {error}", file.display()),
        }
        vars.extend(environment);
        LaunchSettings {
            folder: folder.to_path_buf(),
            vars,
        }
    }

    pub fn get<T: DeserializeOwned>(&self, prefix: &str) -> T {
        envy::prefixed(prefix)
            .from_iter(self.vars.clone())
            .unwrap_or_else(|error| {
                panic!(
                    "{prefix}* settings, from the environment or {}: {error}",
                    self.folder.join(LAUNCH_FILE).display()
                )
            })
    }

    /// Relative to the binary's folder, so a binary finds its files however it's started.
    pub fn path(&self, path: &Path) -> PathBuf {
        self.folder.join(path)
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
pub struct BuildInfo {
    pub build: String,
    pub content_version: String,
}

impl BuildInfo {
    pub fn current() -> BuildInfo {
        BuildInfo {
            build: version::build().to_owned(),
            content_version: super::registry().version().0.clone(),
        }
    }
}

/// What a started server prints on stdout, once players can connect.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ReadyLine {
    pub ready: ServerReady,
    pub build: BuildInfo,
    /// What the server did from its start until players could connect.
    pub started: Timeline,
}

/// The ports a started server listens on, announced once players can connect.
#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub struct ServerReady {
    pub http: u16,
    pub udp: u16,
}

/// What a server that hands out test characters takes at [`TEST_CHARACTER_ROUTE`], from the
/// account whose next sign-in plays the character. Asked there, it answers the character the
/// account plays as a [`StandingCharacter`].
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct TestCharacterRequest {
    pub test_character: TestCharacterDef,
    /// Where it starts, in place of where its own start says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Place>,
}

impl TestCharacterRequest {
    /// What the account's next sign-in joins as. Refused, saying why, where the character breaks a
    /// rule its file would be held to, or starts where nobody may.
    pub fn staged(&self, content: &Content, off: &OffFrame) -> Result<JoinAs, String> {
        let snapshot = self.test_character.snapshot(content);
        let start = self.start.unwrap_or_else(|| start_of(content, &snapshot));
        let problems = self
            .test_character
            .problems(content, Some(off))
            .into_errors();
        if let Some(first) = problems.into_iter().next() {
            return Err(format!("{}: {}", first.pointer, first.problem));
        }
        area::check_place(content, start, Some(off))
            .map_err(|problem| format!("/start: {problem}"))?;
        if let Some(problem) = area_instance::starts_inside(content, start) {
            return Err(format!("/start: {problem}"));
        }
        Ok(JoinAs {
            snapshot,
            start,
            origin: JoinOrigin::Staged,
        })
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct ServerConfig {
    pub bind: IpAddr,
    pub port: u16,
    /// The first of the ports players' clients connect to play at, as many in a row as
    /// `max_clients` needs; 0 takes any free ones.
    pub udp_port: u16,
    /// The address players reach this machine at, which the connect tokens it hands out name, so
    /// a client that came by another address can't connect.
    pub public_ip: IpAddr,
    pub max_clients: usize,
    /// How many instances of the game's instanced areas run at once.
    pub max_instances: u32,
    pub content_dir: PathBuf,
    pub character_spawn_policy: SpawnPolicy,
    pub characters_immortal: bool,
    pub daylight: ServerDaylight,
    /// The hour of the day a fixed daylight holds at, or a turning one starts from in place of the
    /// game's own start, 0 to 24.
    pub hour: Option<HourOfDay>,
    pub weather: ServerWeather,
    pub rng_seed: Option<u64>,
    pub daily_reset_utc_hour: UtcHour,
    pub auth: AuthMode,
    pub test_characters: bool,
    pub exit_on_stdin_eof: bool,
    /// Where the game is saved.
    pub store: RecordStoreAddress,
    /// How long the game plays on between two saves of it.
    pub checkpoint_every: Seconds,
    /// Where the server keeps what it works out from the game's content, to read again.
    pub derived_dir: PathBuf,
    /// The most that folder may hold.
    pub derived_most: Bytes,
}

impl ServerConfig {
    /// How the server runs the game's day.
    pub fn day(&self) -> ServerDay {
        ServerDay {
            daylight: self.daylight,
            hour: self.hour,
        }
    }

    /// A server for a tool on this machine to play `content_dir` on alone: on any free ports of
    /// the loopback, signing players in without asking, handing out test characters, stopping
    /// with the tool that started it and saving to a file in `run`, the folder that goes with the
    /// run.
    pub fn local(content_dir: PathBuf, run: &Path) -> ServerConfig {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        ServerConfig {
            bind: loopback,
            port: 0,
            udp_port: 0,
            public_ip: loopback,
            max_clients: 8,
            max_instances: 8,
            content_dir,
            character_spawn_policy: SpawnPolicy::Map,
            characters_immortal: false,
            daylight: ServerDaylight::Turning,
            hour: None,
            weather: ServerWeather::Turning,
            rng_seed: None,
            daily_reset_utc_hour: UtcHour::MIDNIGHT,
            auth: AuthMode::Fake,
            test_characters: true,
            exit_on_stdin_eof: true,
            store: RecordStoreAddress::file(&run.join(LOCAL_STORE)),
            checkpoint_every: LOCAL_CHECKPOINT_EVERY,
            derived_dir: run.join(LOCAL_DERIVED),
            derived_most: LOCAL_DERIVED_MOST,
        }
    }
}

const LOCAL_STORE: &str = "records.sqlite";
const LOCAL_CHECKPOINT_EVERY: Seconds = Seconds(30.0);
const LOCAL_DERIVED: &str = "derived";
/// The most a tool on this machine keeps of what it works out from a game's content.
pub const LOCAL_DERIVED_MOST: Bytes = Bytes(4 * 1024 * 1024 * 1024);

/// How a server runs the game's day: as its daylight says, held at `hour` where that is fixed, and
/// starting from it where the day turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerDay {
    pub daylight: ServerDaylight,
    pub hour: Option<HourOfDay>,
}

impl ServerDay {
    pub const TURNING: ServerDay = ServerDay {
        daylight: ServerDaylight::Turning,
        hour: None,
    };

    /// The course the day of `content` runs on a server that starts it `now`, the same in every
    /// world the server makes: none for a game with no day cycle.
    pub fn course(self, content: &Content, now: UnixMillis) -> Option<TimeCourse<HourOfDay>> {
        content
            .built::<GameSettings>()
            .daylight
            .as_ref()
            .map(|cycle| cycle.course(self, now))
    }
}

/// Whether a game's day turns on the server, holds at its start hour, or holds at the hour the
/// server is given, as tests that compare how the world looks need it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerDaylight {
    Turning,
    Still,
    Fixed,
}

/// Whether every area's weather turns from spell to spell on the server, or holds at its first, as
/// tests that compare how the world looks need it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerWeather {
    Turning,
    Still,
}

impl ServerWeather {
    /// The course the weather runs on a server that started `at`.
    pub fn course(self, at: UnixMillis) -> TimeCourse<usize> {
        match self {
            ServerWeather::Turning => TimeCourse::Since(at),
            ServerWeather::Still => TimeCourse::Held(0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    Oidc,
    Fake,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct ClientConfig {
    pub game_server_url: String,
    pub auth: AuthMode,
    /// Signs in as this token, without asking the player.
    pub access_token: Option<String>,
    pub profile_dir: PathBuf,
    /// The player's settings must be saved in the profile and read whole: the client panics
    /// rather than start on defaults, as a player's does when its settings are missing, don't
    /// parse or hold anything it doesn't read.
    pub strict_settings: bool,
    pub exit_on_stdin_eof: bool,
    pub probe: Option<SocketAddr>,
    /// Where releases are published: a client whose server runs another build installs that
    /// build's client from there, when it was built with a release key.
    pub releases_url: Option<String>,
    /// The build this client updated itself from, which it sets on the restart after an update.
    pub updated_from: Option<String>,
    /// The most the profile may keep of what the client works out from the game's content.
    pub derived_most: Bytes,
}

impl ClientConfig {
    /// The variable a client sets on the restart after an update, naming the build it replaced.
    pub fn updated_from_var() -> String {
        format!("{CLIENT_ENV_PREFIX}UPDATED_FROM")
    }
}

pub fn env_of<T: Serialize>(prefix: &str, config: &T) -> Vec<(String, String)> {
    let value = serde_json::to_value(config).expect("a flat config");
    let fields = value.as_object().expect("a flat config");
    fields
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(field, value)| {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            (format!("{prefix}{}", field.to_ascii_uppercase()), text)
        })
        .collect()
}

/// Starts the game server `binary` with `envs` and waits until it prints its ready line, echoing
/// whatever else it prints. The server is killed when it doesn't get ready within `ready_within`.
pub fn start_game_server(
    binary: &Path,
    envs: impl IntoIterator<Item = (String, String)>,
    ready_within: Duration,
) -> Result<(Child, ReadyLine), String> {
    let mut process = Command::new(binary)
        .envs(envs)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{} doesn't run: {error}", binary.display()))?;
    let stdout = process.stdout.take().expect("a piped stdout");
    let (ready, readied) = channel();
    crate::core::work::service(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<ReadyLine>(&line) {
                Ok(line) => {
                    let _ = ready.send(line);
                }
                Err(_) => println!("[game-server] {line}"),
            }
        }
    });
    match readied.recv_timeout(ready_within) {
        Ok(ready) => Ok((process, ready)),
        Err(_) => {
            let _ = process.kill();
            let _ = process.wait();
            Err(format!("{} never got ready", binary.display()))
        }
    }
}

/// The driver of a game client's probe: asks it its frame questions and reads its answers.
/// How often a driver looks again for a client's probe to connect.
const PROBE_POLL: Duration = Duration::from_millis(100);
/// How long an app may take to answer its probe before it counts as hung: far longer than any
/// frame takes, loading included.
const ANSWER_WITHIN: Duration = Duration::from_secs(120);

pub struct ProbeDriver {
    questions: TcpStream,
    answers: BufReader<TcpStream>,
}

impl ProbeDriver {
    /// Waits for the probe of the app running as `app`, a game client or an editor, to connect
    /// to `listener`: refused once the app exits before it does, or `within` passes.
    pub fn accept(
        listener: &TcpListener,
        app: &mut Child,
        within: Duration,
    ) -> Result<ProbeDriver, String> {
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("the probe's port doesn't wait: {error}"))?;
        let deadline = std::time::Instant::now() + within;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(format!("the probe's port fails: {error}")),
            }
            if let Ok(Some(status)) = app.try_wait() {
                return Err(format!(
                    "the app exited ({status}) before its probe connected"
                ));
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("the app's probe didn't connect within {within:?}"));
            }
            std::thread::sleep(PROBE_POLL);
        };
        let answer = |error: std::io::Error| format!("the probe's connection fails: {error}");
        stream.set_nonblocking(false).map_err(answer)?;
        // As the probe's end does: a question sent in pieces must not wait on acknowledgements.
        stream.set_nodelay(true).map_err(answer)?;
        stream
            .set_read_timeout(Some(ANSWER_WITHIN))
            .map_err(answer)?;
        let answers = BufReader::new(stream.try_clone().map_err(answer)?);
        Ok(ProbeDriver {
            questions: stream,
            answers,
        })
    }

    /// The probe's answer, one line of JSON, to `question`.
    pub fn ask(&mut self, question: &impl Serialize) -> Result<String, String> {
        let question = serde_json::to_string(question).expect("a question serializes");
        writeln!(self.questions, "{question}")
            .map_err(|error| format!("the app takes no question: {error}"))?;
        let mut answer = String::new();
        match self.answers.read_line(&mut answer) {
            Ok(0) => Err("the app hung up".to_owned()),
            Ok(_) => Ok(answer),
            Err(error) => Err(format!("the app stopped answering: {error}")),
        }
    }
}

pub fn build_info_line() -> String {
    serde_json::to_string(&BuildInfo::current()).expect("a build info line")
}

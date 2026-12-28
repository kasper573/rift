//! The website, the game server and the game client smoke-tested together from a binaries
//! folder: a player seeded in a stand-in identity provider, with a character made for them,
//! downloads the game client from the site, starts it as extracted, enters the world as that
//! character from the character select screen, and the window must come to look like the trusted
//! snapshot of the game's first view.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::core::content::{Content, ContentScope, FilesystemFolder, with_content};
use engine::core::net::auth::Credentials;
use engine::core::update;
use engine::core::work::wait_for;
use engine::systems::area::character_select::CharacterPlaceIndex;
use engine::systems::launch::{
    self, AuthMode, CLIENT_ENV_PREFIX, ProbeDriver, SERVER_ENV_PREFIX, ServerConfig,
    ServerDaylight, ServerReady, ServerWeather,
};
use engine::systems::player::characters::{AttemptKey, CHARACTERS_ROUTE, CreateCharacter};
use engine::systems::probe::{ProbeFrameQuestion, ProbeSnapshot};
use engine::systems::{GameSettings, load_content};
use image::imageops::FilterType;
use image::{RgbImage, RgbaImage};
use oauth2_test_server::{IssuerConfig, JwtOptionsBuilder, OAuthTestServer};
use openidconnect::{
    AuthUrl, ClientId, EndSessionUrl, IssuerUrl, JsonWebKeySetUrl, RedirectUrl, TokenUrl,
};
use serde::Serialize;
use web_server::{DESKTOP_SIGN_IN_ENV_PREFIX, SignInSettings, WebServerConfig};

#[tokio::main]
async fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let binaries = args
        .next()
        .map(PathBuf::from)
        .expect("usage: smoke <binaries folder> [--snapshot]");
    let taking_snapshot = args.next().as_deref() == Some("--snapshot");
    let binaries = std::path::absolute(&binaries).expect("the binaries folder");
    let scratch = tempfile::tempdir().expect("a scratch folder");

    let provider = OAuthTestServer::start_with_config(IssuerConfig {
        host: LOCALHOST.to_string(),
        default_user_id: PLAYER.to_owned(),
        ..IssuerConfig::default()
    })
    .await;
    let reserved = TcpListener::bind((LOCALHOST, 0)).expect("a free port");
    let site_port = reserved.local_addr().expect("a bound port").port();
    let site = format!("http://{LOCALHOST}:{site_port}");
    let client = provider
        .register_client(
            serde_json::to_value(Registration {
                scope: "openid profile",
                redirect_uris: vec![format!("{site}/auth-callback")],
                token_endpoint_auth_method: "none",
            })
            .expect("a registration"),
        )
        .await;
    let token = provider
        .generate_token(
            &client,
            JwtOptionsBuilder::default()
                .user_id(PLAYER)
                .scope("openid profile")
                .expires_in(3600)
                .build(),
        )
        .await
        .access_token;
    let sign_in = oidc::TokenCheckSettings {
        issuer: provider.issuer().to_owned(),
        client_id: client.client_id.clone(),
        jwks_uri: provider.endpoints.jwks.clone(),
    };

    let releases = releases(&binaries).await;
    let (_game_server, game_server) =
        game_server(&binaries.join("game-server"), &sign_in, scratch.path());
    make_character(&game_server, &token);
    // Held until now so the servers started before the site's don't take its port for their own.
    drop(reserved);
    let _web_server = web_server(
        &binaries.join("web-server"),
        &site,
        site_port,
        game_server,
        &provider,
        &client.client_id,
        &releases,
    );

    let download = ureq::get(format!("{site}/download/{}", update::platform()))
        .call()
        .expect("the site hands out the game client")
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_vec()
        .expect("the download reads");
    let folder = extracted(&download, &scratch.path().join("player"));

    let display = Display::start();
    let driver = TcpListener::bind((LOCALHOST, 0)).expect("a port for the probe");
    let mut client = game_client(
        &folder,
        &token,
        &display,
        driver.local_addr().expect("a bound port"),
    );
    let mut probe = Probe::accept(&driver, &mut client);
    let content = game_content();
    probe.choose_character(&content);
    enter(&client, &display);
    probe.arrive(&content);

    let pictures = scratch.path().join("pictures");
    std::fs::create_dir_all(&pictures).expect("a folder for pictures");
    if taking_snapshot {
        let settled = probe.settled(&pictures);
        settled.save(snapshot_path()).expect("the snapshot written");
        println!(
            "the settled window is the new snapshot, {}: look at it before trusting it",
            snapshot_path().display()
        );
        return ExitCode::SUCCESS;
    }
    let snapshot = image::open(snapshot_path())
        .expect("the trusted snapshot: take it with --snapshot")
        .to_rgba8();
    let (resemblance, seen) = probe.until_alike(&snapshot, &pictures);
    if resemblance < LOOKS_ALIKE {
        let kept = std::path::absolute("target/smoke/seen.png").expect("a path");
        std::fs::create_dir_all(kept.parent().expect("a folder")).expect("target/smoke");
        seen.save(&kept).expect("the window as seen");
        eprintln!(
            "the window never came to look like the snapshot (resemblance {resemblance:.2}, \
             wanted {LOOKS_ALIKE}): the closest it came is in {}, the snapshot in {}",
            kept.display(),
            snapshot_path().display()
        );
        // Returned rather than exited with, so everything the smoke started is stopped first.
        return ExitCode::FAILURE;
    }
    println!(
        "the seeded player joined on the game client downloaded from the site, and it drew the game \
         (resemblance {resemblance:.2})"
    );
    ExitCode::SUCCESS
}

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const PLAYER: &str = "smoke";
const CHARACTER: &str = "Smoke";
const SEED: u64 = 7;
/// "The same picture", tolerant of those around the player moving and of how a rasterizer rounds;
/// a blank, dark or world-less window falls well short of it.
const LOOKS_ALIKE: f32 = 0.95;
/// How alike two looks a second apart must be for the window to count as still.
const STILL: f32 = 0.97;
/// How long the window must stay still to count as settled.
const SETTLED_FOR: u32 = 10;
/// How much of a picture one colour may fill before it counts as blank.
const BLANK: f32 = 0.9;
/// What a software renderer needs to load the game and draw it.
const DRAWN_WITHIN: Duration = Duration::from_secs(300);
const READY_WITHIN: Duration = Duration::from_secs(120);
const SCREEN: (u32, u32) = (1280, 720);
/// The software rasterizer every machine has, so every machine draws the snapshot alike.
const RASTERIZER: &str = "llvmpipe";

/// The game client's probe, as its driver.
struct Probe(ProbeDriver);

impl Probe {
    fn accept(driver: &TcpListener, client: &mut Running) -> Probe {
        Probe(
            ProbeDriver::accept(driver, &mut client.0, READY_WITHIN)
                .unwrap_or_else(|problem| panic!("{problem}")),
        )
    }

    fn ask(&mut self, question: &ProbeFrameQuestion) -> String {
        self.0.ask(question).expect("the probe answers")
    }

    fn snapshot(&mut self, content: &Content) -> ProbeSnapshot {
        let answer = self.ask(&ProbeFrameQuestion::Snapshot);
        let (snapshot, _) = with_content(ContentScope::of(content), || {
            serde_json::from_str(&answer).expect("a snapshot")
        });
        snapshot
    }

    /// Waits for the character select screen to show the player's character chosen.
    fn choose_character(&mut self, content: &Content) {
        let deadline = Instant::now() + DRAWN_WITHIN;
        loop {
            let chosen = self.snapshot(content).characters.is_some_and(|select| {
                select.revealed
                    && select.chosen.is_some_and(|place| {
                        select
                            .places
                            .iter()
                            .any(|shown| shown.place == place && shown.character.is_some())
                    })
            });
            if chosen {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the character select screen never showed the player's character chosen"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Waits for the player to stand in the game's spawn area, which they do once its content is
    /// loaded and the area is drawn.
    fn arrive(&mut self, content: &Content) {
        let area = content.built::<GameSettings>().start.area;
        let deadline = Instant::now() + DRAWN_WITHIN;
        loop {
            let snapshot = self.snapshot(content);
            if snapshot.sight.me.is_some() && snapshot.sight.area == Some(area) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the player never arrived in the spawn area"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// The window as it shows now.
    fn look(&mut self, pictures: &Path) -> RgbaImage {
        let path = pictures.join("look.png");
        let answer = self.ask(&ProbeFrameQuestion::Picture { path: path.clone() });
        assert_eq!(answer.trim(), "true", "the client pictured its window");
        image::open(&path).expect("a picture").to_rgba8()
    }

    /// Watches the window until it looks like `snapshot`, or the time runs out; answers how close
    /// it came, and the look that came closest.
    fn until_alike(&mut self, snapshot: &RgbaImage, pictures: &Path) -> (f32, RgbaImage) {
        let deadline = Instant::now() + DRAWN_WITHIN;
        let mut closest: Option<(f32, RgbaImage)> = None;
        while Instant::now() < deadline {
            let seen = self.look(pictures);
            let alike = resemblance(&seen, snapshot);
            if closest.as_ref().is_none_or(|(best, _)| alike >= *best) {
                closest = Some((alike, seen));
            }
            if alike >= LOOKS_ALIKE {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        closest.expect("a look at the window")
    }

    /// Watches the window until the picture holds still, as it does once the view's reveal has
    /// played.
    fn settled(&mut self, pictures: &Path) -> RgbaImage {
        let deadline = Instant::now() + DRAWN_WITHIN;
        let mut last = self.look(pictures);
        let mut still = 0;
        while still < SETTLED_FOR {
            assert!(
                Instant::now() < deadline,
                "the window never settled on a picture"
            );
            std::thread::sleep(Duration::from_secs(1));
            let seen = self.look(pictures);
            let held = resemblance(&seen, &last) >= STILL && !blank(&seen);
            still = if held { still + 1 } else { 0 };
            last = seen;
        }
        last
    }
}

/// Makes the player a character at the first place, in its class's starting look, as the creator
/// would.
fn make_character(game_server: &ServerReady, token: &str) {
    let asked = CreateCharacter {
        request: AttemptKey(1),
        name: CHARACTER.to_owned(),
        class: None,
        place: CharacterPlaceIndex(0),
        appearance: None,
    };
    ureq::post(format!(
        "http://{LOCALHOST}:{}{CHARACTERS_ROUTE}",
        game_server.http
    ))
    .header(
        "Authorization",
        Credentials::from_access_token(token).authorization,
    )
    .header("Content-Type", "application/json")
    .send(serde_json::to_string(&asked).expect("a request serializes"))
    .expect("the game server makes the player a character");
}

/// Presses Enter in the client's window, as a player enters the world as the character chosen.
/// Nothing hands out keyboard focus without a window manager, so the window is given it first.
fn enter(client: &Running, display: &Display) {
    let pid = client.0.id().to_string();
    let pressed = Command::new("xdotool")
        .env("DISPLAY", format!(":{}", display.number))
        .args(["search", "--sync", "--onlyvisible", "--pid", &pid, "."])
        .args(["windowfocus", "--sync", "key", "Return"])
        .output()
        .expect("xdotool runs: the smoke test presses keys in the client's window with it");
    assert!(
        pressed.status.success(),
        "xdotool pressed no key: {}",
        String::from_utf8_lossy(&pressed.stderr)
    );
}

/// A private X display for the client's window, gone when dropped.
struct Display {
    _server: Running,
    number: String,
}

impl Display {
    fn start() -> Display {
        let mut server = Command::new("Xvfb")
            .args(["-displayfd", "1", "-screen", "0"])
            .arg(format!("{}x{}x24", SCREEN.0, SCREEN.1))
            .stdout(Stdio::piped())
            .spawn()
            .expect("Xvfb runs: the smoke test draws the client on a display of its own");
        let mut number = String::new();
        let mut stdout = server.stdout.take().expect("a piped stdout");
        let mut byte = [0];
        while stdout.read(&mut byte).is_ok_and(|read| read == 1) && byte[0] != b'\n' {
            number.push(char::from(byte[0]));
        }
        assert!(!number.is_empty(), "Xvfb named its display");
        Display {
            _server: Running(server),
            number,
        }
    }
}

/// How alike two pictures are, from 0 to 1: one less their mean difference in colour, seen small
/// enough that a few pixels of difference in where something stands barely count.
fn resemblance(a: &RgbaImage, b: &RgbaImage) -> f32 {
    let (a, b) = (thumbnail(a), thumbnail(b));
    let difference: u64 = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    1.0 - difference as f32 / (a.as_raw().len() as f32 * 255.0)
}

fn thumbnail(picture: &RgbaImage) -> RgbImage {
    let picture = image::DynamicImage::ImageRgba8(picture.clone()).to_rgb8();
    image::imageops::resize(&picture, THUMBNAIL.0, THUMBNAIL.1, FilterType::Triangle)
}

const THUMBNAIL: (u32, u32) = (64, 36);

/// Whether one colour fills nearly all of `picture`.
fn blank(picture: &RgbaImage) -> bool {
    histogram(picture).into_iter().any(|share| share >= BLANK)
}

const BINS: usize = 8;
const SAMPLES: u32 = 64;

fn histogram(picture: &RgbaImage) -> Vec<f32> {
    let mut counts = vec![0.0; BINS * BINS * BINS];
    let (width, height) = picture.dimensions();
    let bin = |channel: u8| channel as usize * BINS / 256;
    for y in 0..SAMPLES {
        for x in 0..SAMPLES {
            let [r, g, b, _] = picture
                .get_pixel(x * width / SAMPLES, y * height / SAMPLES)
                .0;
            counts[(bin(r) * BINS + bin(g)) * BINS + bin(b)] += 1.0;
        }
    }
    let total = (SAMPLES * SAMPLES) as f32;
    counts.iter().map(|count| count / total).collect()
}

fn snapshot_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("snapshot.png")
}

fn game_content() -> Content {
    let folder = Arc::new(FilesystemFolder(game()));
    let purpose = engine::core::content::LoadPurpose::Play;
    wait_for(|off| load_content(folder, "smoke", purpose, off))
        .unwrap_or_else(|report| panic!("the game loads: {report}"))
}

/// The game a new project starts from: a whole game, as a player sees one.
fn game() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../editor/templates/new_game")
}

#[derive(Serialize)]
struct Registration {
    scope: &'static str,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: &'static str,
}

/// A binary of the folder running, stopped when dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The game client in `folder`, as its player starts it there, but signed in as `token`,
/// drawing on `display` and answering the probe's driver at `driver`.
fn game_client(
    folder: &Path,
    token: &str,
    display: &Display,
    driver: std::net::SocketAddr,
) -> Running {
    let binary = folder.join("game-client");
    let probe = driver.to_string();
    Running(
        Command::new(&binary)
            .current_dir(folder)
            .env_remove("WAYLAND_DISPLAY")
            .env("DISPLAY", format!(":{}", display.number))
            .env("WGPU_ADAPTER_NAME", RASTERIZER)
            .env(format!("{CLIENT_ENV_PREFIX}ACCESS_TOKEN"), token)
            .env(format!("{CLIENT_ENV_PREFIX}PROBE"), probe)
            .env(format!("{CLIENT_ENV_PREFIX}EXIT_ON_STDIN_EOF"), "true")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{} doesn't run: {error}", binary.display())),
    )
}

/// Where releases are published, holding a release of the game client in `binaries`.
async fn releases(binaries: &Path) -> String {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(gz);
    archive
        .append_path_with_name(binaries.join(update::CLIENT_BINARY), update::CLIENT_BINARY)
        .expect("the game client archived");
    let archive = archive
        .into_inner()
        .and_then(|gz| gz.finish())
        .expect("the release's archive");
    let listener = tokio::net::TcpListener::bind((LOCALHOST, 0))
        .await
        .expect("a port for the releases");
    let address = listener.local_addr().expect("a bound port");
    let route = format!(
        "/{RELEASE}/{}-{}.tar.gz",
        update::CLIENT_BINARY,
        update::platform()
    );
    let releases =
        axum::Router::new().route(&route, axum::routing::get(move || async move { archive }));
    tokio::spawn(async move { axum::serve(listener, releases).await });
    format!("http://{address}")
}

/// The one folder `archive` extracts to in `into`.
fn extracted(archive: &[u8], into: &Path) -> PathBuf {
    tar::Archive::new(flate2::read::GzDecoder::new(archive))
        .unpack(into)
        .expect("the download extracts");
    let mut folders = std::fs::read_dir(into)
        .expect("the extracted download")
        .map(|entry| entry.expect("an entry").path());
    let folder = folders.next().expect("a folder in the download");
    assert!(
        folders.next().is_none() && folder.is_dir(),
        "the download extracts to one folder"
    );
    folder
}

const RELEASE: &str = "smoke";

/// The game server on the game, taking the seeded player's tokens, once players can connect.
fn game_server(
    binary: &Path,
    sign_in: &oidc::TokenCheckSettings,
    run: &Path,
) -> (Running, ServerReady) {
    let config = ServerConfig {
        characters_immortal: true,
        daylight: ServerDaylight::Still,
        weather: ServerWeather::Still,
        rng_seed: Some(SEED),
        auth: AuthMode::Oidc,
        test_characters: false,
        ..ServerConfig::local(std::path::absolute(game()).expect("the game"), run)
    };
    let (child, ready) = launch::start_game_server(
        binary,
        launch::env_of(SERVER_ENV_PREFIX, &config)
            .into_iter()
            .chain(launch::env_of(oidc::ENV_PREFIX, sign_in)),
        READY_WITHIN,
    )
    .expect("the game server gets ready");
    (Running(child), ready.ready)
}

/// The game server's site at `site`, signing players in on `provider`, once it answers.
fn web_server(
    binary: &Path,
    site: &str,
    port: u16,
    game_server: ServerReady,
    provider: &OAuthTestServer,
    client: &str,
    releases: &str,
) -> Running {
    let game_server_url = format!("http://{LOCALHOST}:{}", game_server.http);
    let config = WebServerConfig {
        bind: LOCALHOST,
        port,
        redirect_uri: RedirectUrl::new(format!("{site}/auth-callback")).expect("a url"),
        game_server_url: game_server_url.clone(),
        game_server_internal_url: game_server_url,
        downloads_url: releases.to_owned(),
        release: RELEASE.to_owned(),
        preview_video_folder: PathBuf::from("no-preview-videos"),
    };
    let sign_in = SignInSettings {
        issuer: IssuerUrl::new(provider.issuer().to_owned()).expect("a url"),
        client_id: ClientId::new(client.to_owned()),
        jwks_uri: JsonWebKeySetUrl::new(provider.endpoints.jwks.clone()).expect("a url"),
        token_uri: TokenUrl::new(provider.endpoints.token.clone()).expect("a url"),
        authorization_uri: AuthUrl::new(provider.endpoints.authorize.clone()).expect("a url"),
        end_session_uri: EndSessionUrl::new(format!("{site}/")).expect("a url"),
        account_uri: None,
    };
    let desktop_sign_in = oidc::BrowserSignInSettings {
        client_id: client.to_owned(),
        authorization_uri: provider.endpoints.authorize.clone(),
        sign_up_uri: provider.endpoints.authorize.clone(),
        token_uri: provider.endpoints.token.clone(),
    };
    let running = Running(
        Command::new(binary)
            .envs(launch::env_of(web_server::ENV_PREFIX, &config))
            .envs(launch::env_of(oidc::ENV_PREFIX, &sign_in))
            .envs(launch::env_of(DESKTOP_SIGN_IN_ENV_PREFIX, &desktop_sign_in))
            .spawn()
            .unwrap_or_else(|error| panic!("{} doesn't run: {error}", binary.display())),
    );
    let since = Instant::now();
    while ureq::get(site).call().is_err() {
        assert!(
            since.elapsed() < READY_WITHIN,
            "the web server never answered"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    running
}

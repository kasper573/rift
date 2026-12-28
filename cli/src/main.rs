mod ask;
mod bench;
mod binaries;
mod check;
mod dialogue;
mod dump;
mod fit;
mod folder;
mod headless;
mod loadtest;
mod play;
mod profile;
mod records;
mod render;
mod search;
mod server;

use std::num::NonZeroU32;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use engine::core::budget::Budget;
use engine::core::ground::{GROUND_BLOCKS, GROUND_TILES, GROUND_TILES_DRAWN};
use engine::core::parts::PARTS;
use engine::core::render::world::gpu::arena::PROP_INSTANCES;
use engine::core::render::world::gpu::impostor::IMPOSTORS;
use engine::core::units::{Bytes, Meters};
use engine::systems::movement::field::WALK_FIELDS;

// The server's own allocator setup, so the bench's ticks allocate exactly as production does.
service::heap_profiling!();

/// Tools for a game made with rift.
#[derive(Parser)]
#[command(name = "rift")]
struct Rift {
    /// A folder to keep what the tools work out from a game's content in, to read again on the
    /// next run; without one, they work it out every run.
    #[arg(long, global = true)]
    derived: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Checks that a game folder loads whole and that every file reads as the editor writes it.
    Check {
        game: PathBuf,
        /// Writes what the check spent its time on, stretch by stretch, to this file as JSON.
        #[arg(long, value_name = "PATH")]
        timings: Option<PathBuf>,
    },
    /// Rewrites every file of a game folder that doesn't read as the editor writes it, as the editor
    /// writes it.
    Format { game: PathBuf },
    /// Writes what GAME holds once loaded into the folder OUT, one JSON file a definition, every
    /// default written out, for two games to be compared value for value. With `--compare`, tells
    /// how two such folders differ instead.
    Dump {
        /// The game folder, or the dump to compare from.
        #[arg(value_name = "GAME|BEFORE")]
        game: PathBuf,
        /// The folder to write, or the dump to compare with.
        #[arg(value_name = "OUT|AFTER")]
        out: PathBuf,
        /// How many 64 metre tiles along each side of an area to tell what grows and where bodies
        /// walk on, spread evenly, beside every tile something stands on. An area of no more tiles
        /// than that many squared is told whole. Compares only with a dump of the same side.
        #[arg(
            long,
            value_name = "SIDE",
            default_value = "32",
            conflicts_with = "compare"
        )]
        ground_lattice: NonZeroU32,
        /// Tells beside them every tile whose ground the game's files say at its finest, and every
        /// tile with or beside anything laid, strewn or placed: slow on a large game.
        #[arg(long, conflicts_with = "compare")]
        every_laid_tile: bool,
        /// Prints how the dumps BEFORE and AFTER differ, failing on a difference not allowed.
        #[arg(long)]
        compare: bool,
        /// Prints every value whole, where a line otherwise shows the beginning of a long one.
        #[arg(long, requires = "compare")]
        whole: bool,
        /// A JSON file naming what each thing of BEFORE is called in AFTER.
        #[arg(long, requires = "compare")]
        map: Option<PathBuf>,
        /// A JSON file listing the differences that are meant.
        #[arg(long, requires = "compare")]
        allowed: Option<PathBuf>,
    },
    /// Shapes the outline of each PROP of GAME, named by its path in the game folder, round all of
    /// its model a walker would meet, as the editor fits it, and signs its model as taken in.
    Fit {
        game: PathBuf,
        #[arg(required = true)]
        props: Vec<String>,
        /// How tall the walker stands, in metres: the game's player unless given. A height below
        /// a tree's crown fits its trunk alone.
        #[arg(long)]
        tall: Option<f64>,
        /// Signs the models as they are and leaves the outlines alone: those of the PROPs named,
        /// which are any files or things with a model here.
        #[arg(long, conflicts_with = "tall")]
        as_is: bool,
    },
    /// Answers the probe's questions about GAME itself, one JSON line each from stdin to stdout, as
    /// a game client playing it would; a snapshot only a client answers.
    Ask { game: PathBuf },
    /// Draws a piece of a game off screen.
    #[command(subcommand)]
    Render(Render),
    /// The game server's ticks under a load of players playing, on a generated game, the crowd,
    /// or on GAME; with GAME, then the game client's and the editor's frame rates, and whether the
    /// server and the client hold their memory level as a player plays it.
    Bench {
        game: Option<PathBuf>,
        /// Spreads the server bench's players over the area rather than crowding them on its spawn.
        #[arg(long)]
        spread: bool,
        /// Measures the server at this many areas, `--repeat` times, rather than the bench's own
        /// load.
        #[arg(long, conflicts_with = "capacity")]
        areas: Option<usize>,
        /// Finds the most areas the server ticks within its budget, rather than measuring one
        /// load to compare builds by.
        #[arg(long)]
        capacity: bool,
        /// Runs only these parts of the bench, each named once.
        #[arg(long, value_enum)]
        only: Vec<bench::BenchPart>,
        /// Runs only the scenarios whose names match, `*` standing for anything.
        #[arg(long)]
        scenario: Option<String>,
        /// The game's scenarios file, naming what the scenarios play with; `bench/scenarios.json`
        /// in the game's folder unless given, and the content fills whatever neither names.
        #[arg(long)]
        scenarios: Option<PathBuf>,
        /// The video presets to run the scenarios at.
        #[arg(long, value_enum, default_value_t = render::VideoFilter::Highest)]
        video: render::VideoFilter,
        /// How many times each scenario runs, or the server is measured at `--areas`; the report
        /// keeps the median run and the spread.
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        /// Where the report is written.
        #[arg(long, default_value = "bench-report.json")]
        report: PathBuf,
        /// A report of an earlier run to compare against: fails when a scenario got worse.
        #[arg(long)]
        compare: Option<PathBuf>,
        /// The adapter the client must draw on; the bench refuses to run on another.
        #[arg(long)]
        adapter: Option<String>,
        /// One short scenario per target without criteria, proving the harness alone.
        #[arg(long)]
        smoke: bool,
        /// Has the client and the editor time every run of every system through each scenario,
        /// for the report to tell where a frame's time goes. The timing costs frames, so a run
        /// with it tells nothing of how fast they are.
        #[arg(long)]
        systems: bool,
        /// Judges the client by what a machine of few cores must hold: a display's rate and a
        /// longer arrival. The bench confines nothing itself: start it confined to the cores
        /// meant, as with `taskset`.
        #[arg(long)]
        confined: bool,
        /// Plays GAME out for this many ticks, the server bench's players at large where its
        /// creatures and people live, and tells what each came to rather than measure it: a line for
        /// each tick and area, of the seed, the tick, the area's name and the hashes of its
        /// positions, health, statuses, bags and quests, with tabs between. Two runs of a game that
        /// plays the same tell the same.
        #[arg(long, value_name = "TICKS", requires = "game",
              conflicts_with_all = ["areas", "capacity", "only", "spread"])]
        replay: Option<usize>,
        /// What the replay's draws of chance are seeded with, the replay told once for each given;
        /// the bench's own seed unless given.
        #[arg(long = "seed", value_name = "SEED", requires = "replay")]
        seeds: Vec<u64>,
        /// An area to replay, by its path in the game folder, one or more; the initial spawn's
        /// unless given.
        #[arg(long = "in", value_name = "AREA", requires = "replay")]
        replayed_areas: Vec<String>,
        /// The file the replay is written to; stdout unless given.
        #[arg(long = "out", value_name = "PATH", requires = "replay")]
        replay_out: Option<PathBuf>,
    },
    /// Simulated players against a running game server that takes any account's sign-in:
    /// COUNT of them, or as many as it holds within its tick budget.
    Loadtest {
        /// The game server's HTTP address.
        #[arg(long)]
        http: String,
        count: Option<usize>,
    },
    /// Plays characters of GAME on a running game server with no window: does what each JSON line
    /// of stdin tells one of them (sign in and join, send a request, say what it sees, leave),
    /// until stdin closes.
    Play {
        game: PathBuf,
        /// The game server's HTTP address.
        #[arg(long)]
        http: String,
    },
    /// Samples game-server-profiling playing the crowd, or GAME, under load, with perf, into OUT:
    /// CPU by function, CPU by system, and the heap's allocations.
    Profile {
        game: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// What a game server keeps.
    #[command(subcommand)]
    Records(records::Records),
    /// Prints the JSON Schema of a protocol the binaries speak.
    #[command(subcommand)]
    Schema(Schema),
}

#[derive(Subcommand)]
enum Render {
    /// Draws SHOT, a JSON file naming an area of GAME, a lens and the bodies standing in it, through
    /// the world's own camera as the picture OUT.
    Area {
        game: PathBuf,
        shot: PathBuf,
        out: PathBuf,
        /// Draws the shot a second time in a process of its own and prints how far the two
        /// pictures differ, failing when they differ by more than the eye can tell.
        #[arg(long)]
        check_determinism: bool,
        /// The folder the renderer keeps what it works out once and reads again (the models'
        /// impostors) in, as a player's profile keeps it: a fresh one for this run when not
        /// given.
        #[arg(long)]
        profile: Option<PathBuf>,
    },
    /// Films the vfx SHEET lays out, a JSON file of tiles that each name a vfx of GAME, what
    /// fills its parameters and what it plays on (a body that holds it or is dealt it, a prop, a
    /// patch of ground or a path), as the video OUT, through ffmpeg: page after page of tiles,
    /// each circled by a camera of its own. With every tile filmed, names the vfx of GAME that no
    /// tile shows.
    Vfx {
        game: PathBuf,
        sheet: PathBuf,
        out: PathBuf,
        /// The tiles to film, by patterns their labels match, such as "Hit:*": every tile of the
        /// sheet when none is given.
        names: Vec<String>,
    },
    /// Draws the dialogue of GAME once for every style a line is set in and every state a choice
    /// shows, over grounds from the lightest to the darkest and the busiest, as the pictures of the
    /// folder OUT.
    Dialogue {
        game: PathBuf,
        out: PathBuf,
        /// Pictures to draw the dialogue over too, such as frames of the game.
        #[arg(long)]
        over: Vec<PathBuf>,
    },
}

#[derive(Subcommand)]
enum Schema {
    /// What a game client started with a probe address answers on it.
    Probe,
    /// What a game server prints once ready, and what its test routes take.
    Server,
    /// What `rift bench` writes as its report.
    Bench,
    /// What `rift play` takes on stdin, among it every request a game client sends, and what it
    /// prints.
    Play,
}

fn main() {
    engine::core::timeline::start();
    engine::core::par::start();
    TOOLS.adopt();
    let rift = Rift::parse();
    if let Some(folder) = rift.derived {
        engine::core::derived::install(folder, engine::systems::launch::LOCAL_DERIVED_MOST);
    }
    match rift.command {
        Command::Check { game, timings } => check::run(&game, timings.as_deref()),
        Command::Format { game } => check::format(&game),
        Command::Dump {
            game,
            out,
            ground_lattice,
            every_laid_tile,
            compare,
            whole,
            map,
            allowed,
        } => {
            if compare {
                std::process::exit(dump::compare::run(
                    (&game, &out),
                    map.as_deref(),
                    allowed.as_deref(),
                    whole,
                ));
            }
            let ground = dump::GroundAsked {
                lattice: ground_lattice,
                every_laid: every_laid_tile,
            };
            if let Err(failure) = dump::run(&game, &out, ground) {
                eprintln!("{failure}");
                std::process::exit(1);
            }
        }
        Command::Fit {
            game,
            props,
            as_is: true,
            ..
        } => fit::sign(&game, &props),
        Command::Fit {
            game, props, tall, ..
        } => fit::run(&game, tall.map(Meters), &props),
        Command::Ask { game } => ask::run(&game),
        Command::Render(Render::Area {
            game,
            shot,
            out,
            check_determinism,
            profile,
        }) => {
            if check_determinism {
                if let Err(failure) =
                    render::check_determinism(&game, &shot, &out, profile.as_deref())
                {
                    eprintln!("{failure}");
                    std::process::exit(1);
                }
            } else {
                render::area(&game, &shot, &out, profile.as_deref());
            }
        }
        Command::Render(Render::Vfx {
            game,
            sheet,
            out,
            names,
        }) => render::vfx::run(&game, &sheet, &out, &names),
        Command::Render(Render::Dialogue { game, out, over }) => dialogue::run(&game, &out, &over),
        Command::Bench {
            game,
            spread,
            areas,
            capacity,
            only,
            scenario,
            scenarios,
            video,
            repeat,
            report,
            compare,
            adapter,
            smoke,
            systems,
            confined,
            replay,
            seeds,
            replayed_areas,
            replay_out,
        } => {
            let args = bench::BenchArgs {
                game,
                spread,
                areas,
                capacity,
                only,
                scenario,
                scenarios,
                video,
                repeat,
                report,
                compare,
                adapter,
                smoke,
                systems,
                confined,
                replay,
                seeds,
                replayed_areas,
                replay_out,
            };
            match bench::run(&args) {
                Ok(code) => std::process::exit(code),
                Err(failure) => {
                    eprintln!("{failure}");
                    std::process::exit(2);
                }
            }
        }
        Command::Loadtest { http, count } => {
            if let Err(failure) = loadtest::run(&http, count) {
                eprintln!("{failure}");
                std::process::exit(1);
            }
        }
        Command::Play { game, http } => {
            if let Err(failure) = play::run(&game, &http) {
                eprintln!("{failure}");
                std::process::exit(1);
            }
        }
        Command::Profile { game, out } => profile::run(game.as_deref(), &out),
        Command::Records(records) => records::run(records),
        Command::Schema(Schema::Probe) => println!("{}", engine::systems::probe::schema()),
        Command::Schema(Schema::Server) => println!("{}", engine::systems::launch::server_schema()),
        Command::Schema(Schema::Bench) => println!("{}", bench::schema()),
        Command::Schema(Schema::Play) => {
            println!("{}", engine::systems::player::headless::schema())
        }
    }
}

/// What `rift` may hold while one of its commands works through a game.
static TOOLS: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(512)),
    (&GROUND_BLOCKS, Bytes::mebibytes(256)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(256)),
    (&WALK_FIELDS, Bytes::mebibytes(256)),
    (&PARTS, Bytes::mebibytes(256)),
    (&IMPOSTORS, Bytes::mebibytes(256)),
    (&PROP_INSTANCES, Bytes::mebibytes(160)),
]);

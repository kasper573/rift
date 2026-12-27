# CLAUDE.md

## General

- Terseness above all: This repo should contain only our business logic. Anything else should be outsourced to well established crates or services. Ie. we don't want to build an ECS, a graphics engine, a ui framework, a tiling engine, audio engine, etc. We want to build a game, and the code in this repo should reflect that.
- Correctness & clarity comes before performance.
- Tests assert on contracts, never implementation details.
- No mitigation fixes or hacks. Refactoring is encouraged: Don't hunt symptoms, fix root causes.
- No paintjobs. Think longterm when adding features. Again, refactoring is encouraged: Don't just layer code on top of code without thinking about the longterm design. Entropy is the enemy.
- Performance targets are met only by making the engine fast: The engine never holds a timing chosen with a target or a gate in mind, and nothing in it is shaped to look done sooner than it is: no timeout, patience or deadline that ends a wait early (lifting a cover, revealing a view, calling a load finished) before the thing waited on is truly done, no cap that stops work so a measure comes out under its gate, no path a benchmark takes that a player doesn't. A wait ends when what it waits on is done, and work that never ends is a bug to find and fix, never a reason to give up on it. When a target is missed, the engine is optimised or redesigned until it is met. If after thorough experimentation and research you can prove that a performance target is fundamentally impossible to meet, you may leave it as best you can make it, write down the failure and proof in a separate notes document, and report it back to the user at the end of your task.
- Build once, run everywhere. The same binary (applies to all binaries in the repo) should be able to run in any environment. If assets or environment variables are changed the runtime should work anyway. (Note that runtimes may still panic or have degraded behavior if essential assets are missing)
- No hardcoded environment defaults: Panic if an env var is missing or invalid. Makes mistakes loud and obvious and forces environments to be well and explicitly configured. Also aids with the "build once, run everywhere" principle.
- The only constants embedded in the engine are truly generic ones. A constant that could ever conflict with a game designer's vision (how far an npc wanders, how long a fight lasts, how much something costs) is not an engine constant: it is game content, a field of a content type or a game setting, and the engine reads it from there. When a value can be derived from content, derive it rather than invent it.
- The engine ships as binaries, and a game uses it through them alone: their settings, `rift`, and the protocols they speak, whose schemas `rift schema` prints (the game client's probe, the game server's routes, `rift play`). A game needs no other interface, so anything a game must do with the engine goes through one of these.
- Runtimes speak only protocols and know no infrastructure: sign-in is OpenID Connect with every endpoint configured, metrics are Prometheus exposition, profiles are pprof over HTTP, logs go to stdout. Nothing in the code, docs or configuration names an identity provider, a proxy, an observability product or a host.
- The game client's probe is a public protocol, and `rift schema probe` its schema. When a consumer needs to see something the probe doesn't report, extend the probe (`engine/src/systems/probe/`), never another channel.
- A text names a thing of the game only by a reference to it (`<ref>path</ref>`), never by its name typed out: an npc, a quest, an item, a skill, a creature, an area, a place, a status, a row of the rules, whatever players read the name of. The name is looked up as the text is loaded, so a rename reaches every text without anything rewritten, and the loader refuses a reference to nothing. This holds for every text players or designers read: content and catalogs, the starter's and the templates' among them, and what code puts into words, where a thing's name is an argument taken from the thing. A field for such a text is a `GameText`, or a `Phrase` or `ScriptText` where it takes more, never a `String`. A type whose things players read the name of is one a text can refer to, and states the `forms` of the name beside it, since a sentence may need the name bent as its language bends it: which forms there are is the game's to say, never the engine's.
- The engine targets native desktop: the server and the game client. There is no browser client and no platform adapter; code uses the operating system's facilities (threads, files, sockets) directly. What differs between desktop operating systems stays inside well established crates and bevy.
- Saved data carries no compatibility promise. The engine is in rapid development, and a change may change the shape of what the store holds (saved characters, records) freely: there are no migrations, and no code keeps reading what an earlier build wrote. Design the data as it should be, never around what saved data happens to hold already.
- Avoid layout shifts, and keep the ones that remain small. A layout shifts only when its user finds the shift intuitive and justified, as when they add content that overflows. It never shifts in a way that annoys: hovering something must not make the list around it jump.
- A key is shown only where pressing it works. A hotkey indicator (a key cap, a hint that names the input that does something) is on screen only while that input, pressed right then, does what the hint says: never on a thing that can't be acted on where it shows, in a view whose inputs another view has taken over, or for a binding that another binding answers first.
- The interface explains itself. A label, and where a thing stands, say what it is, so nothing needs a description or a helper text beside it. An explaining text is a last resort, kept for what is truly complicated, and a description that only repeats its label is never written. This is about explanation alone: flavour text, an item's description and other world-building text are content, and welcome.
- A choice between kinds is a dropdown that reveals the chosen kind's own fields, on the same line when they are few: `[doesn't respawn v]`, or `[respawns after v] [300 s]`. Never a row of buttons that toggle the kind. In the editor and in the game alike.
- The engine ships no player-facing words. Everything a player reads or hears from the engine (labels, buttons, headings, hints, refusals, notifications, what a screen reader names) is a message of the game's catalog, `game.messages.json`, in ICU MessageFormat, declared in its system's section with the `messages!` macro, which states every argument a message takes and its kind; the loader refuses a message that uses any other. A sentence is always one message with named arguments, never composed in code: no joining messages or a message and literal text, no word order, plurals, articles or casing decided in code, and numbers the player reads are arguments of a message so the locale formats them. Only layout stays in code (a separator between independent things side by side). Logs, panics and what the loader tells a designer stay English.

## Security

Security by obscurity or trusting the client is never allowed. All server features must assume malicious clients exist and will attempt to abuse every vulnerability. The server should be designed in such a way that a malicious client even with perfect knowledge of the entire system is unable to abuse the system. This not only concerns general infrastructure security, but also gameplay security (ie. restricting clients access to resources and features only they should have access to).

Every security concern, whether raised or discovered, is tested: a test that tries the abuse. When the test shows the abuse working, that approves the fix, and the fix then makes the test pass. A fix is never written ahead of its test, which keeps out speculative, bloated safeguards. A concern goes unfixed only when a test tries it and the abuse doesn't work.

## Code style

- Prioritize simplicity, stability (extensible, not brittle), readability — then performance.
- small, simple `macro_rules!` codegen is allowed to reduce boilerplate, but complex macros are entirely forbidden.
- Files read consumer-first: public API at top, private helpers at the bottom.
- No inline tests: every test lives in its crate's `tests/` folder, against the public API. No doc tests either: code in documentation is marked `ignore`, since `cargo test --doc` costs seconds on every crate for what the crate's tests already check.
- Use `Option`/`Result` and sum types over sentinels/casts. No `unsafe` without a justifying comment.
  Avoid `unwrap`/`panic!` off the test path unless an invariant is truly guaranteed.
- Newtype every float/int that carries a precise unit or id (`Seconds`, `Millis`, `NpcId`) — never
  semantic type aliases. The reader must not have to guess a unit, and the type replaces a comment.
  Plain primitives are fine only for obvious-to-everyone concepts (e.g. `health: f32`).
- Game mechanics on the server draw randomness only from their world's `Rng` resource, seeded by the server's `rng_seed` (drawn and logged when unset), so a seeded world plays out alike from run to run. All other randomness stays unseeded: secrets such as sign-in tickets come from the OS, and clients draw as they please. Benchmarks set a seed; tests run on a random one, and must hold on any.
- Don't use #[must_use]. Only when clippy recommends it or when it's absolutely critical.
- Use serde and envy for all json/env serialization and deserialization. No custom parsing code. And use the derive macros, not the imperative APIs.
- Data crosses JSON only through its Rust type. Code that knows a field's name must hold the type that declares it: never read or write `serde_json::Value` by literal key (`value["field"]`, `.get("field")`, `json!({...})` built in place of a struct), never branch on a serde tag string, never rebuild a type's file layout by hand. An untyped path compiles against whatever the files happen to look like today, so when the type changes it silently reads nothing and writes files the loader refuses.
- Content is read and written only as its engine type, through the same code the loader uses: `FolderReader` (in the editor `Editor::read::<Row>` and `write_content`), which parses fields, held data and bundle parts, and writes them back the way the game does. Bundle part paths come from the type's `Bundle` and `PartSpec`.
- `serde_json::Value` is for data whose shape is genuinely unknown at compile time: the schema-driven forms, whose keys come from the JSON Schema they walk, and raw-JSON fallbacks. Needing a field by name there means the code needs the type instead.
- When a type can't hold what a tool needs (a thing that still lacks a value, a draft mid-edit), extend the engine type to hold it (as `ReadSoFar<Row>` does) rather than dropping to `Value`. `just lint` refuses literal-key JSON access outside the schema-driven forms.
- Aim for single source of truth (however do not conflate this with DRY. Code duplication is allowed and is not the same thing as SSoT).
- Any and all public type names must be intuitive and not ambigious if listed alongside other public types. Do not rely on crate namespacing to disambiguate.
- A folder may never contain only one file, with the exception of common crate root folders like `src`, `static`, `assets`, `templates`, etc.
- Avoid the use of #[cfg]. Only reach for it when it's absolutely necessary, and keep the usage count as low as possible.

## Architecture

1. The engine crate's `src/` is organized into `core/` and `systems/`; its content is not code, but a game folder read at runtime:

`core/`:

- code that may be reused by all systems
- typically low level systems and primitives
- may not depend on high level systems
- must be abstract and pluggable: systems integrate with core, core never reaches into a system. Never create a `systems::x` that mirrors a `core::x`. If core code seems to need a system, that's a sign core isn't abstract enough — make it extensible (traits, messages, registries, callbacks) and put the game-specific glue in the relevant feature.

`systems/`:

- high level systems and compositions of core primitives
- the majority of our game mechanics goes here
- may depend on other high level systems

The content layer is a game folder: folders arranged however the game likes, in which every file says what it is by its name: `<name>.<type>.json`, a media file `<name>.<type>.<ext>` with its fields in the `<name>.<type>.json` beside it (a prop's or a body's glTF, a sound's clip), a code file `<name>.<type>.<ext>` with its fields in the comment that opens it (a shader's source), or a bundle folder `<name>.<type>/` holding its `config.json` and its parts (an area's scene with its height and paint maps). The game's settings are `game.settings.json`, and other media and notes sit anywhere. A content type implements `ContentFile` (its `TABLE`, and `check` for the rules a schema can't state), a type whose things are more than their fields (media, code or parts) also `Bundle`, and is registered in `systems::tables()`. A type whose things are too small for files of their own is a table of `rules.json` instead (`FileShape::Row`): each row goes by its `word`, which is how references name it. Rows a designer sorts into lists of their own (the memories) are kept by the files of another type instead (`FileShape::RowOf`), under words unique in the whole game. A reference names a file by its path in the game folder; loading resolves every path to a `ContentId`, newtyped per type (`ItemId`, `NpcId`, …) and valid only within the `Content` it was resolved against. What players keep names a file by its identity instead (`ContentScope::saves`), the path it was made at, which the file states as `id` once it is elsewhere, so ids are ordered by identity and a rename moves none; a type a save can name sets `ContentFile::SAVED`. A file is laid over its type's default file, `starter/default.<type>.json`, and over the file it is `based_on`, where the type has them (`ContentFile::DEFAULTED`, `ContentFile::BASED`): each object type a file states says whether it is laid as a group or as one value (`laid_as_group`, `laid_as_value`), and each field only the thing itself can state is marked `SchemaMark::Essential`. Content files stay separate and reference each other only loosely by path, never by embedding another file's content (a file may still nest its own data). Content types live in core/_ or systems/_.

Code must not depend on arbitrary game content, so the same server and client can run any game's data:

- Code never names a content file. A file that stands for a generic system or mechanic (an interface sound, a quest marker) fills a slot of the settings' `interface`, and what sets off an input action is bound in their `controls`: enums name the slots and the actions, and every game must fill and bind them all, in its settings or their default file, checked at load. Never make a piece of content (a character, an item, a quest) a slot.
- When code needs content for a role, the content says which file plays it: the game's settings (`GameSettings::start`), or the file the role belongs to (a terrain's `footstep`).
- Only content files name media; another game reskins with its own files.
- Integration tests name content by its path.

2. The ui and bevy/\* crates may not depend on other crates in this repo. They may depend on third party crates.

3. The ui crate is the interface the editor and the game share: its look and every general-purpose egui component (fields, chips, cards, panels, menus, dialogs, floating labels, painted patterns, wording helpers). A component that isn't about one mechanic or one editor view lives there, so the game and the editor never draw the same thing two ways; a crate's own UI code keeps only what is about its domain. The editor and the engine reach egui and its extension crates only through ui's re-exports (`ui::egui`, …), so they always build against the versions ui is built on; bevy_egui stays their own dependency, as the host that runs egui inside bevy.

## Tests

- The suite is a set of contracts: each test states a scenario we want to support and asserts it through what a player, a designer or the loader sees and does (a mechanic's outcome, what lands in the files, what a view shows, what the loader accepts or refuses). Never through a helper, an intermediate state or the code's structure, which a refactor must be free to change.
- Tests are added economically, as entropy is the enemy here as everywhere. A scenario gets one test; its variations are cases of that test, not copies of it. A bug fix earns a test only when it reveals a scenario no test states yet; otherwise it extends the test that owns the scenario, or adds nothing. Never add tests for coverage, one per fix or per function. A test that duplicates another, pins an implementation detail or asserts something trivial is a cost, not a safeguard: delete it.
- `just test` is unit and integration tests only, each isolated and fast: a test pulls in no more code than the slice of mechanics it verifies. Never start a game server, a client or a window in a test; that is the benches' alone. Sign-in is tested against a fake OpenID Connect provider run inside the test, on the auth code as library code.
- Tests never read a shipped game (the editor's templates), but for the one test whose subject is the starter itself: making a new game from it. A test declares the small game it needs in code with `testkit::Game`, only the files it reads, and loads it through the real loader; `engine_rows()` and `whole()` exist for the few tests about the whole game contract. The templates are checked by `just lint`, through `rift check`.
- Mechanics run in `testkit::Sim`: a bare world holding the test's game, stepped through only the real engine systems the test adds, in the server's order, with the clock advanced by the test rather than waited on. Never reimplement or stub a system to make a test pass. When a mechanic can't be exercised without the whole server or client, it isn't modular enough: refactor it until it can.

## Builds

- Run every heavy process inside a memory-capped scope of its own, so a runaway is killed alone and never takes the machine down with it: every cargo build, test and bench, and every binary started from a build (the editor, the client, the servers, the smoke, a display server like Xvfb) or the recipes that start them. A program running code just written is the likeliest runaway of all: never start one uncapped, however briefly. On Linux, `systemd-run --user --scope -q -p MemoryMax=<cap> -p MemorySwapMax=0 <command>` (the recipes in the Justfile run their commands plain; wrap the `just` call the same way). The cap is yours to choose for the machine you are on, but it must leave the rest of the machine, its desktop and whoever is at it, enough to stay responsive, and less still when you know it is shared, such as with other agents at work on it. A process over the cap dies with "Killed": rerun a build with fewer jobs (`CARGO_BUILD_JOBS`), and treat a program killed this way as a bug to find, never as a reason to raise the cap.
- Work builds on the dev profile, made for iterating; `release` is the build that ships, and only `just archives` (CI's way to a release asset) and `just profile` build it. Build it yourself only when the task needs the shipped build, such as an issue that only a release build shows: `just profile=release <recipe>`.
- Recipes share one build: every cargo build in the Justfile passes `{{shared}}` (the whole workspace, on the recipe's profile) and picks its targets with `--bin` or `--test`. A narrower package set, a flag like `RUSTFLAGS` or a profile of its own builds bevy and the engine again beside the first build. A build script watches only what should change the build, never what changes as code is edited (the git index): one that runs again recompiles everything above it.
- Clean up unused cargo build output: `target/` grows by tens of gigabytes across profiles and feature sets and the disk is shared with everything else here. After a task, `cargo clean -p <crate>` for crates whose artifacts are stale, or `cargo clean` outright when `du -sh target` passes 50 GB.

## Verification

Before you start work on a task run benchmarks via `just bench` and save the results to a temporary file.

After you finish the task:

- `cargo fmt` · `just lint` (clippy among it, no warnings) · `just test` · `just dist`, and `just smoke target/dist` when the change reaches the website or the game client.
- Run benchmarks again and compare the results to the previous run. If there is a significant regression, investigate and fix it.

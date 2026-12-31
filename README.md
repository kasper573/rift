# rift

An mmorpg engine and editor, written in Rust on [Bevy](https://bevyengine.org/).

The engine plays whatever game folder it's given: the same server and clients run any game, without a
rebuild. It's released as binaries, and a game is made, played, tested and hosted with those binaries
alone.

> An example game is available at http://k573.dev

## What's here

| Folder | What it is |
| --- | --- |
| [`engine/`](engine) | The engine: the simulation the server and client share, and the game client. |
| [`game-server/`](game-server) | The game server: plays a game's world for its clients, and serves its content. |
| [`editor/`](editor) | The editor: opens a game folder, edits it through the engine's own loader and writer, and play-tests it on the engine's binaries. New games start from its templates. |
| [`cli/`](cli) | `rift`, the command line tool: checks, renders, benches, load tests and profiles a game. |
| [`web-server/`](web-server) | A game's website: its pages, sign-in, and the game client's downloads. |
| [`oidc/`](oidc), [`service/`](service) | Sign-in through any OpenID Connect provider, and what the HTTP services share: metrics and profiles. |
| [`ui/`](ui) | The interface the editor and the game share: colors, shapes, text roles, fonts and every general-purpose egui component, so both look and behave alike. |
| [`bevy/`](bevy) | Bevy plugins that know nothing of rift: entity replication and a server-authoritative terminal. |
| [`smoke/`](smoke) | The website, the game server and the game client, smoke-tested together: a player of a stand-in identity provider downloads the client from the site, starts it as extracted, and its window must come to look like `smoke/snapshot.png`. |
| [`testkit/`](testkit) | What the tests and the server bench stand on: small games declared in code, and a bare world of only the systems a test runs. |
| [`lint/`](lint), [`suite/`](suite) | What `just lint` and `just test` run: the repo's own lints, and every test binary at once. |

## Releases

Every push to `main` publishes a release, tagged by its day and commit (`2026.10.29-a06ecda6`). Releases
are never replaced, and each publish thins out the older ones, deleting them along with their tags:

- every release less than 2 days old stays;
- from 2 to 30 days old, only the last release of each day stays;
- after that, only the last release of each month stays.

A game pins a release and moves on when it chooses, within that schedule. Each release holds an archive per
binary and platform, `<binary>-<platform>.tar.gz` (`.zip` on Windows), each holding just the binary:

| Binary | Platforms | What it is |
| --- | --- | --- |
| `game-server` | Linux, Windows, macOS | Runs a game folder for players to join. |
| `game-client` | Linux, Windows, macOS | The game, for players. |
| `editor` | Linux, Windows, macOS | Makes and changes games. |
| `rift` | Linux, Windows, macOS | The command line tool. |
| `web-server` | Linux, Windows, macOS | A game's website. |
| `game-server-profiling` | Linux | `game-server` with the symbols and frame pointers a sampling profiler reads. |

Every archive comes with its minisign signature beside it, `<archive>.minisig`, made with the release
key whose public half is [`release.pub`](release.pub). A build reports its release's tag as its build
(`--build-info`), and a release build has the key built in: a game client whose server runs another
build downloads that build's `game-client` archive, installs it only when the key signed it, and starts
again on it. A build made without the key (`RIFT_RELEASE_KEY` unset when it was built), or a client
started without `RIFT_CLIENT_RELEASES_URL`, tells the player to start a client of the server's build
instead.

Archives extracted into one folder make a **binaries folder**: `editor` and `rift` find `game-server`,
`game-client` and `game-server-profiling` beside themselves. `just dist` builds this machine's
binaries into such a folder, `target/dist/`, so an unreleased build runs as a release would.

## The rift tool

`rift` is the command line tool a game is checked, measured and inspected with. It works on a game
folder, and starts the other binaries from its own binaries folder when a command needs them.

| Command | What it does |
| --- | --- |
| [`rift check <game>`](#checking-a-game) | Checks that the game loads whole and reads as the editor writes it. |
| [`rift format <game>`](#checking-a-game) | Rewrites the files that don't. |
| [`rift dump <game> <out>`](#comparing-games) | Writes what the game holds once loaded, for two games to be compared value for value. |
| [`rift fit <game> <prop>…`](#fitting-outlines) | Draws props' outlines round their models, and signs the models. |
| [`rift ask <game>`](#asking-about-a-game) | Answers the probe's questions about the game, without a client. |
| [`rift render area <game> <shot> <out>`](#rendering-an-area) | Draws a picture of an area off screen. |
| [`rift render dialogue <game> <out>`](#rendering-the-dialogue) | Draws the dialogue in every style it sets, over many grounds. |
| [`rift render vfx <game> <sheet> <out> [name]…`](#filming-vfx) | Films a sheet of the game's vfx as a video. |
| [`rift bench [game]`](#benching) | Measures the server's ticks under a load of players playing, and on a game also the client's and the editor's frame rates and memory. |
| [`rift loadtest --http <url> [count]`](#load-testing-a-server) | Connects simulated players to a running game server. |
| [`rift play <game> --http <url>`](#playing-without-a-window) | Plays characters on a running game server with no window, doing what it is told on stdin. |
| [`rift profile --out <dir> [game]`](#profiling-the-server) | Samples the game server under load. |
| [`rift records push <game> --store <address>`](#pushing-the-records) | Brings what a game server keeps to the shapes this build reads, dropping what no longer fits. |
| [`rift schema <protocol>`](#schemas) | Prints the JSON Schema of a protocol the binaries speak. |

`rift help <command>` lists every flag of a command.

### Checking a game

```sh
rift check <game>
rift format <game>
```

`rift check` fails unless the game loads whole and every file reads exactly as the editor writes it,
so that saving the game in the editor changes only what was edited. A game holds only what its
designers authored: a file worked out from others (a map's pictures, a coarser level of the ground)
is no part of any bundle, and the check refuses it. `rift format` rewrites the files that read
otherwise: what each holds stays, only its layout changes.

### Comparing games

```sh
rift dump <game> <out> [--ground-lattice <side>] [--every-laid-tile]
rift dump --compare <before> <after> [--whole] [--map <file>] [--allowed <file>]
```

`rift dump` loads the game whole, as `rift check` does, and writes what it holds into the empty folder
`<out>`: `dump.json` says what was dumped and how the rows stand of each table of `rules.json` whose
order means something (the rarities and the emotes), `definitions/` holds every content file under its path in
the game folder, `stated/` tells for each value of each whether the thing's own file, the one it is
based on or its kind's default file states it, `models/` tells what a game reads of each model file,
and `built/` holds what the engine makes of them, with
the size and BLAKE3 hash of every other file of the game (pictures, sounds, models, painted ground,
notes) in `built/files.json`. Files and folders whose name starts with a dot are left out. A definition says every field its file leaves
out, whichever file states it, and is written in one form (keys sorted, each number in its shortest
text), so two games that hold the same have equal definitions byte for byte however their files put
it. A default file is no definition, and a comparison leaves `stated/` out.

A model is told by the names in it: of each shape how many triangles it has, the box they fill, what
of it glows and hashes of the rest, of each material its look, of each clip how long it lasts and a
hash of its keys, and of each joint and point where it rests. The marks on a clip are its body's, and
stand in `built/bodies/`.

A condition a definition states by itself, where nothing does anything (who may wear an item, whom a
thing is there for, when a lamp is lit), is a formula, and one condition can be put in more than one.
`built/conditions/` tells each as the tree the engine makes of it, by where its definition states it,
and a comparison reads a definition with those trees in place of its formulas: two games that state
one condition in other words hold the same.

Each area is told in `built/areas/` as it stands once everything is laid on it, by what stands there and
where, never by the order the engine holds it in. How the ground lies (its heights, paint, liquids,
what is walked on and heard underfoot, the ground props take, the lines of sight that are shut), what
grows and where bodies walk is told of 64 metre tiles: every tile something stands on, and up to
`<side>` × `<side>` spread evenly over the area, 32 unless given. An area of no more tiles than that is
told whole. `--every-laid-tile` adds every tile whose ground the files say at its finest, and every one
with or beside anything laid, strewn or placed: the rest of a large area is made of its coarse ground
alone. Each area's file says the side asked for (`lattice`) and whether it holds every tile (`tiles`:
`every`, `laid` or `sampled`), so a comparison of dumps of different sides fails. Its `ground` hashes
all the area's painted ground, whichever tiles are told.

`rift dump` ends by printing a hash for each area, of all it tells of how the area stands and what its
scripts do: two builds that print one hash for an area have it play the same, as far as a dump tells.

`rift dump --compare` prints each difference between two such dumps, one a line and a long value cut
short unless `--whole` is given, and fails on any that
the file `--allowed` names doesn't list. `--map` names a file that tells what each thing of the first
is called in the second:

```json
{
  "names": {
    "npc/wolf.npc.json": "beasts/wolf.npc.json",
    "npc/wolf.voice.json": "beasts/wolf.npc.json#voice",
    "status/venom.damage_type.json": "rules.json#damage_types/venom"
  },
  "fields": { "npc": { "/loot/items/*/chance": "/drops/*/chance" } },
  "words": { "npc": { "/attitude": { "hostile": "attacks" } } },
  "gained": { "npc": { "/drops/*/most": 1 } },
  "worked_out": [{ "kind": "npc", "field": "/range", "rule": "a range is two numbers" }],
  "areas": ["world/moor.area"]
}
```

| Field | What it says |
| --- | --- |
| `names` | The new name of each thing that has one: a path, `path#table/word` for a row of a table file, or `path#field` for a file that became a part of its owner. Anything else that named that file is compared as holding a copy of it. |
| `fields` | By the kind the old name says, where its fields moved, `*` standing for any index or key. What is under `built/` is compared without it. |
| `words` | By that kind and the field's old place, what each word of a field is written as now. |
| `gained` | By that kind and the field's new place, what a new field holds in a thing that held nothing of it: any other value is a difference. |
| `worked_out` | Fields whose form changed by a rule: counted apart, and never a failure. |
| `areas` | The order the second dump must have its areas in, the first dump's when left out. |

A whole old name in place of a kind speaks of that one definition, ahead of its kind.

The file `--allowed` names is a list of `{"definition", "field", "before", "after", "why"}`, each
letting through one difference of exactly those two values, `null` standing for none. An entry that
matches nothing fails, as do two things that went to one place with no `fields` to keep them apart.

### Fitting outlines

```sh
rift fit <game> [--tall <meters>] <prop>…
rift fit <game> --as-is <prop>…
```

Draws the outline of each prop named, by its path in the game folder, round the ground its model
takes from whoever walks up to it, as the editor's fit does one prop at a time, and writes it into the
prop's `.prop.json`. The outline goes round all of the model a walker would meet, not only what touches
the ground: a boulder that bulges over a narrow foot blocks as far as it bulges, and a crown overhead is
walked under. A walker is as tall as the game's player unless `--tall` says otherwise; a low height fits
a tree to its trunk alone.

It then signs the model: `asset.generator` in the `.prop.glb` holds a hash of the rest of the file. The
editor signs each model it takes in. When another program saves the model the hash no longer fits, and
`rift check` notes that the model is not taken in yet and that its outline may not fit it. That is never
a failure: the game loads as it is. `--as-is` signs the models alone, for outlines that are right
already.

### What the binaries work out for themselves

A game ships only what its designers authored. Everything worked out from it (the coarser levels of
an area's ground over the tiles authored under them, the pictures of the maps a player opens) is
worked out by the binary that needs it, where it needs it, and kept on its own machine to read
again, as a graphics driver keeps the shaders it compiled. Each piece is named by a hash of the
files it was worked out from, so a change to the game works out again only what the change reaches.
The game client and the editor keep it in their profile, the game server in its `DERIVED_DIR`, and
`rift` in the folder `--derived` names, each held under a size it may not pass, the pieces read
longest ago let go first.

The maps show each area as a survey map draws it. The game client draws each square as it is first
looked at, the coarsest first, and keeps the picture.

### Asking about a game

```sh
rift ask <game>
```

Reads the [probe](#protocols)'s questions from stdin, one JSON line each, and answers each on stdout as
a game client playing the game would. It answers the questions about the game itself, such as
where its things are and how its ground walks; a snapshot of what a client shows needs a client.

### Rendering an area

```sh
rift render area <game> <shot> <out>
```

Draws the picture `<out>` of an area through the world's own camera and lights, the vfx its props
play at the shot's hour included, to hold how the game looks against a reference picture. The shot
is a JSON file that names the area, the lens, and the bodies standing in it. One of them may be
`"followed": true`, which clears what hides it as the game does round a player's own character. The
same shot draws the same picture every time, and `--check-determinism` proves it: it draws the shot twice, each in a
process of its own, and fails when the two pictures differ by more than the eye can tell.

### Rendering the dialogue

```sh
rift render dialogue <game> <out> [--over <picture>…]
```

Draws the game's dialogue off screen into the folder `<out>`, once for every style a line is set in
(each ink, voice and motion, alone and together, keys, a narrator, a line part typed) and every state
a choice and its tags show, over the lightest, darkest and most saturated grounds and bands of all of
them side by side, and over each picture `--over` names, such as frames of the game. Each picture is
named `<ground>-<specimen>.png`, so how the dialogue reads over whatever a game puts behind it is seen
in one go.

### Filming vfx

```sh
rift render vfx <game> <sheet> <out> [name]…
```

Films the vfx the sheet lays out as the video `<out>`, through `ffmpeg`. The sheet is a JSON file of
tiles, each naming a vfx, what fills its parameters and what it plays on: a body that holds it or is
dealt it, a prop, a patch of ground or a path. The tiles fill page after page, each circled by a camera
of its own. Names film only the tiles whose labels match, `*` standing for anything: `'Hit:*'`. With
every tile filmed, it names the vfx of the game that no tile shows.

### Benching

```sh
rift bench                  # the server's ticks, on a large game generated in code
rift bench <game>           # the whole bench on a game
```

Without a game, `rift bench` measures only the server. On a game it runs five parts in order, or only
those `--only` names:

| Part | What it measures | Needs |
| --- | --- | --- |
| `server` | How long the server takes to tick copies of the game's spawn area, each full of players playing. | |
| `client` | The game client's frame rate through a catalogue of scenarios. | Linux |
| `editor` | The editor's frame rate through scenarios of its own. | Linux |
| `load` | How long the game takes to be ready: loaded, a server booted, `rift check` run twice and `rift ask`'s first answer. | |
| `memory` | Whether the server and the client hold their memory level as a player plays and travels. | Linux |

The server and load parts run inside `rift` itself, the load part timing the binaries it starts. The
client, editor and memory parts start `game-server`, `game-client` and
`editor` from the binaries folder, and play them on a desktop of the bench's own: a headless `weston`
screen drawn on through `Xwayland`, the window seated there by `xdotool`, and a silent sink on a
PulseAudio-compatible sound server (`pactl`). The frame rate is then the program's alone, and
nothing reaches the machine's display or speakers.

#### The server part

The server part ticks 100 copies of the game's spawn area, each a world of its own as the
server keeps one, with 25 players in each and the game's own NPCs about them, the clients
connected and sent everything that changes. The players join as the game's test characters
and play through the game's own requests, each in a role:

| Role | Share | What it does |
| --- | --- | --- |
| fighters | two in five | Use the skills on their bars at the nearest foe, and use what their bags hold to be used. |
| walkers | two in five | Click a stride ahead across the area every second and a half, never standing long. |
| talkers | one in five | Walk up to the nearest one who talks, and pick their way through the conversation. |

One player in twenty also stands at the market, searching it, listing goods and buying, and the
market starts holding ten listings for every player, as a server's does once its players have
traded a while. Without a
game the bench plays the crowd, a game generated in code to load a server: a wide area of raiders
that hunt whoever comes near and townsfolk who roam and stop to talk, and test characters who
carry swords, potions, gold and goods. It plays the crowd twice, the second time in a corner of an
area as wide as a continent.

It measures the simulation alone first, then with the clients connected, each over 200 ticks
once the players' ground is held and the warmup is past, and reports the mean, p50, p99 and
worst tick, what replication adds, the market's traffic, and how many players were walking and
talking as the run ended. `--areas` measures another load, and `--capacity` searches for the
most areas the server ticks within its budget instead, which takes minutes and reports nothing
to compare by.

#### Scenarios

A scenario is a few seconds of play: the server stages the scene, then the bench plays it as a person
would, through the program's own bindings, confirming each input through the probe before the next.

| Scenario | What plays |
| --- | --- |
| `desktop` | The emptiest view of the engine's own new game, at the lowest settings. It checks the bench's desktop rather than the game: see [below](#what-a-scenario-must-meet). |
| `open` | The client's opening, from the player's entry into the world until the scenery stands, on a profile no client has run the game on. |
| `still` | A still view of the game's home place. |
| `orbit` | The camera turned a full circle there. |
| `horizon` | The camera tilted there to look out over the land, as far as it lies. |
| `horizon-orbit` | The camera, looking out over the land there, turned a full circle. |
| `zoom` | The camera zoomed in as near as it comes and back out as far as it goes. |
| `lookout` | The camera turned a full circle looking out from the game's lookout, the high place the view takes in the most land from. |
| `journey` | The player put at each place of a journey across the home area in turn, each arrival timed until its scenery stands. |
| `ride` | A ride over the land on the game's riding mount, from home some hundreds of metres off, and back. |
| `fly` | A flight on the game's flying mount, looking out over the land, from home some hundreds of metres off, and back. |
| `travel` | A long flight on that mount over new ground, stopping all along the way, each stop timed until its scenery stands. |
| `walk` | A walk from home across open ground, and back. |
| `crossings` | A warp out of the home area crossed, and back. |
| `combat` | Fights staged at the game's crowd place. |
| `map` | The map opened, zoomed out as far as it goes and dragged about, then zoomed in as far as it goes and dragged about. |
| `ui-storm` | Every tab of the menu opened and swept, then the interface dragged, scrolled and typed into. |
| `night` | A walk from the game's spawn past the lights nearest it at midnight, then fights staged from the light nearest the game's crowd place. |
| `players` | Fifty other players walking about the game's spawn, in view. |
| `editor-open` | The editor's opening, until the area the game starts in stands in view. |
| `editor-camera` | The stage of that area turned, panned, and flicked in and out. |
| `editor-zoom-out` | The stage drawn back from as near as it comes to as far as it goes a few steps at a time, turned all the way round at each. |
| `editor-fly` | The stage drawn in close and dragged along the ground, drag after drag, and back. |
| `editor-jump` | The stage drawn back, dragged far off and drawn in close there, to three other parts of the area. |
| `editor-brush` | Its terrain sculpted. |
| `editor-brush-wide` | Its terrain sculpted with the brush at its largest, from farther back. |
| `editor-place` | Props put down with a click each. |
| `editor-move` | What the stage holds near its middle dragged about. |
| `editor-pack` | Boxes drawn for packs of its first creature to live in. |
| `editor-strew` | Boxes drawn for a scatter of one of its props. |
| `editor-clipboard` | What the stage holds picked, copied, pasted beside it and deleted. |
| `editor-undo` | Strokes of the brush undone, then done again. |
| `editor-scene` | The scene's tree scrolled through, its folders opened and rows in them framed on the stage. |
| `editor-paint` | Its ground painted with its first terrain. |
| `editor-paint-new` | A stroke of a terrain it does not lay yet, begun as soon as its card is picked up, and taken back: of one terrain after another. |
| `editor-liquid` | Hollows flooded with its first liquid, and taken back. |
| `editor-draw` | A floor, a way and a house drawn on dry land, and taken back. |
| `editor-drag-built` | A house dragged over the ground and back. |
| `editor-switch` | The game's widest other area searched for and opened in a tab of its own, the first area's tab clicked again, and the other closed. |
| `editor-overview` | The stage of the home area turned and panned, drawn back as far as it goes. |
| `editor-spin` | The camera turned full circle where it stands, down to the ground and up to the sky over and over on the way round. |
| `editor-travel` | The camera taken kilometres over new ground by the wheel, trip after trip from there, each timed until the scenery stands where it stops. |

A scenario the game has nothing to play with is left out: `walk` without open ground to walk to,
`crossings` without a warp out of the home area, `combat` without a crowd place, `lookout` and
`journey` without walkable ground, `ride`, `fly` and `travel` without such a mount, `night` without a clock or
a light to walk past, `editor-paint` and `editor-liquid` without a terrain or a liquid,
`editor-paint-new` without a terrain the area does not lay,
`editor-pack` without a creature, `editor-strew` without a prop, `editor-draw` without a floor, a
way or a building, `editor-drag-built` without a building, `editor-switch` without another area.

These flags choose what runs:

| Flag | What it does |
| --- | --- |
| `--only <part>` | Runs only the parts named: `server`, `client`, `editor`, `load`, `memory`. Repeat it to name several. |
| `--scenario <pattern>` | Runs only the scenarios whose names match, `*` standing for anything: `--scenario 'editor-*'`. |
| `--video <preset>` | The video presets the scenarios play at: `highest` (the default), `lowest` or `both`. |
| `--repeat <n>` | Runs each scenario, and the server part, `n` times. The report keeps the median run, and how far the others strayed from it. |
| `--areas <n>` | Measures the server part at `n` areas rather than 100. |
| `--capacity` | Finds the most areas the server ticks within its budget, rather than measuring one load. |
| `--spread` | Spreads the server part's players over the area, rather than crowding them on its spawn. |
| `--adapter <name>` | Refuses to run unless the client draws on this graphics adapter. |
| `--smoke` | Plays one short scenario per program, held to no criteria, to prove the harness alone. |

#### The scenarios file

What the scenarios play with comes from the game. Its scenarios file, `bench/scenarios.json` in the
game folder unless `--scenarios` names another, may name any of these, and the file itself is
optional:

| Field | What it names | When left out |
| --- | --- | --- |
| `home` | The place the scenarios play at, and the area `editor-overview` opens: an `area`, `x` and `y`. | Where the game's characters start. |
| `crowd_place` | A place where foes crowd, for `combat`. | `combat` is left out. |
| `empty_view` | The ground the emptiest view from `home` looks toward. Only `desktop` plays that view, on the engine's own new game. | The view looks straight ahead. |
| `walk_to` | The ground the `walk` ends at. | Open ground some way from home, found in the content. |
| `tabs` | The input actions that open the tabs of the menu `ui-storm` opens, in turn. | Every tab of the menu, the Character tab last. |
| `character` | The test character the scenarios play. | The game's first, or a fresh one where it has none. |
| `lookout` | A high place the view takes in the most land from. | The highest walkable ground of home's area. |
| `journey` | Places far apart, each new to the player, the journey visits in turn. | Walkable ground nearest each point of a four by four lattice over home's area. |
| `ride` | The mount `ride` rides. | The game's first mount that rides the ground. |
| `fly` | The mount `fly` flies. | The game's first mount that flies. |
| `spin` | The view `editor-spin` and `editor-travel` start from: the place it looks `at` (an `area`, `x` and `y`), the `distance` it stands off, and its `yaw` and `pitch` in degrees. | Home, from near the ground. |

#### What a scenario must meet

Every scenario's frames are held to:

- a mean frame rate at or over a floor: its video preset's, and higher for a scenario that asks
  less of the machine, so that weaker machines have room;
- smoothness: outside arrivals, all but a small share of the time passes in frames no slower than
  the preset's floor. The share is of time, not of frames, so a faster machine is judged alike;
- no stall: no frame longer than the stall bound. The editor may take one a scenario, but never a
  freeze, and its opening one more: its window's first picture;
- nothing the view takes in missing outside arrivals. The editor may show a little, measured in
  time; an opening is spared this, as its view is still arriving;
- how long an arrival may take: from a move of the view somewhere new (a warp, a leap of the
  editor's camera, another area opened) until the area stands there. An arrival is judged by its
  time and its stalls alone.

Their values live in the bench alone. A scenario that misses one says by how much, against its
bound.

`--confined` judges the client by what a machine of few cores must hold: the rate a display shows
and a longer arrival. The bench confines nothing itself, since the programs size their thread pools
by the cores they are given: start it confined to the cores meant, as with `taskset`.

The `desktop` scenario guards the measurement itself. The engine's emptiest view must draw far
faster than any floor whatever the benched game costs to draw; when it doesn't, the desktop is
holding the frames back, every scenario would measure the desktop rather than the engine, and the
harness fails. A machine whose load average is over half its cores is warned about, as its frames
measure that load too.

The memory part has rules of its own. It crosses a player back and forth between the spawn area and
the area its first warp leads to, then stands them still: once the first crossings have filled the
caches, the server and the client must hold the memory level those reached. Then it puts the player
through the journey, every place new to them: whatever the caches take, the memory must level off
over the journey's second half rather than grow with every place visited, however far it leads. A
game with no warp out of its spawn area skips the crossings.

#### The replay

```sh
rift bench <game> --replay 3000 --out before.tsv
```

`--replay` plays a game out for as many ticks as it is given and tells what each came to, rather
than measuring anything. A world plays out alike from run to run on one seed, so two replays of a
game are the same file, as are those of two builds or two forms of it that play the same. The server
part's players play it, 25 to an area, spread over where the area's creatures and people live so that
fights, loot, talk and quests all come up: fighters take on every quest they may and pick up what
drops, talkers go round everyone in sight, and the fallen rise again. The clock moves by the tick
alone, and the ticks are counted from when the ground within reach of the players is held. It writes a line for each tick and world, with tabs between:

| Column | What it holds |
| --- | --- |
| seed | What the draws of chance were seeded with: the bench's own seed, or each `--seed` given in turn. |
| tick | The tick, from 1. |
| world | The name of the area: the one of the initial spawn, or each `--in <area>` names by its path. Each is seeded as the server seeds that area's world. |
| positions | A hash of where everything stands. |
| health | A hash of the health of everything that has any. |
| statuses | A hash of the statuses everything is under. |
| bags | A hash of what is in every bag. |
| quests | A hash of how far everyone is with their quests. |

The first column to differ tells what kind of thing drifted, and when. Things are told apart by the
names the game shows for them and where they were made, never by the paths of their files.

#### The report

A run writes its report to `bench-report.json`, or wherever `--report` says, in the shape
`rift schema bench` describes. A log of every step the programs were put through is written beside
it.

`--compare <report>` holds the run against an earlier run's report, and fails when a scenario that
passed now fails, a mean frame rate fell by more than a tenth, a p99 frame time rose by more than
a fifth, a scenario's slowest arrival or a load took a fifth and a quarter of a second longer, or,
measured at the same load, the server's mean tick rose by more than a tenth or its p99 by more than a
fifth:

```sh
rift bench <game> --report before.json    # before a change
rift bench <game> --compare before.json   # after it
```

The exit code says how the run went:

| Code | Meaning |
| --- | --- |
| 0 | Everything passed. |
| 1 | A scenario fell short of its criteria, or the comparison got worse. |
| 2 | A scenario could not be played through. |
| 3 | A process died. |

### Load testing a server

```sh
rift loadtest --http <url> [count]
```

Connects simulated players to a game server that is already running, at its HTTP address, over the
client's own transport. The server must take any account's sign-in (`AUTH` set to `fake`). With a
count, that many players connect and stay until `rift` is stopped. Without one, `rift` searches for
the highest player count the server holds within its tick budget.

### Playing without a window

```sh
rift play <game> --http <url>
```

Plays any number of characters on a game server that is already running, each through a headless
client: a client that signs in, joins and holds its session like a player's, so its character is in
the world as any other is, but that opens no window and draws nothing. What the characters do is up
to whoever runs it: a bot, a load of its own, a film's supporting cast.

`<game>` is the game folder the server runs, which `rift play` names content by; it refuses a server
that runs another game. Every line of stdin is one JSON object telling a client, by a name of your
choosing, what to do:

```json
{"join": {"player": "ada", "token": "<access token>"}}
{"request": {"player": "ada", "request": {"MoveRequest": {"pos": [12.5, 40.0], "seq": 1}}}}
{"look": {"player": "ada"}}
{"leave": {"player": "ada"}}
```

- `join` signs a client in with an access token and joins the game as the test character staged for its
  account, else the character it last played of those that read, else a new one it makes.
- `request` sends the server a request, exactly as a game client sends it: any of the requests a
  game client can make, under its name. The server answers it as it answers a player's.
- `look` asks what the client sees around its character: the part of the probe's snapshot that
  takes no screen to tell (the character, who and what stands near it, what lies on the ground,
  its bag).
- `leave` closes the client, as a player leaving the game does.

Whatever stands in the world is named by its id, the same in every client's eyes: the ids a `look`
and a game client's probe report are the ones a request takes. Content is named by its path in the
game folder. Stdout says how it goes, one JSON line each: `in_world` once a character stands in the
world and `out_of_world` when it leaves it (as it does between areas), `sight` in answer to a `look`,
`dropped` when the server closes a connection, and `refused` for a line that could not be done.
`rift play` runs until stdin closes. `rift schema play` prints the schema of both sides.

### Profiling the server

```sh
rift profile --out <dir> [game]
```

Starts `game-server-profiling` on the game, or on a large game generated in code, loads it with as
many simulated players as it holds within its tick budget, and samples it with `perf` for twenty
seconds. Linux only. It writes into `<dir>`:

| File | What it holds |
| --- | --- |
| `perf.data` | The samples, for `perf` to read. |
| `cpu-by-function.txt` | The CPU time by function. |
| `cpu-by-system.txt` | The CPU time by engine system. |
| `allocations.pb.gz` | What the server's heap holds, in pprof's format. |

### Pushing the records

```sh
rift records push <game> --store <address> [--over <user@host>] [--write]
```

Saved data carries no compatibility promise: a build may change the shape of what a game server
keeps, and a record an earlier build wrote may then not read. A saved character that doesn't read
refuses its player's sign-in, and any other record that doesn't read keeps the server from
starting. `rift records push` brings the store to the shapes this `rift`'s build reads, without
migrating it, as a database tool's push does: it reads every record as the game server reads it, for
`<game>`, and drops whatever of it doesn't read, the least it can: a field the build no longer has, a
list entry without what the build needs of it, and the whole record only when it is without what it
can't be without. Everything that still reads is kept as it is.

It only tells what it would drop, record by record, until it is given `--write`, which writes all of
it in one transaction. Run it with the `rift` of the release the game server runs, while no game
server uses the store: a running server holds characters in memory and writes them back.

`<address>` is the store's address as the game server's `STORE` names it (`postgres://…` or
`sqlite://…`). It runs as well on a store on your own machine, during development, as on one on a
server.

Tip: a database that only its server's machine reaches needs no port opened to it. With
`--over <user@host>`, the push reaches the store through a tunnel over `ssh` to that machine, with
your own keys and `ssh` settings, and `<address>` names the store as that machine reaches it, port
included:

```sh
rift records push <game> --store postgres://<user>:<password>@127.0.0.1:5432/<database> --over <user@host>
rift records push <game> --store postgres://<user>:<password>@127.0.0.1:5432/<database> --over <user@host> --write
```

### Schemas

```sh
rift schema probe    # what a game client started with a probe address answers on it
rift schema server   # what a game server prints once ready, and what its test routes take
rift schema bench    # the report `rift bench` writes
rift schema play     # what `rift play` takes on stdin, every request of a game client among it, and what it prints
```

Each prints the JSON Schema of one of the [protocols](#protocols) the binaries speak, for whatever
drives them to read.

## A game is a folder

A game is a folder of folders, arranged however the game likes, in which each file says what it is
by its name: `fire_priestess.npc.json` is an npc, and the folder `emberfall_shrine.area/` is an area
whose scene and grids are its parts. The game's settings are `game.settings.json` and what it says to
its players `game.messages.json`; everything else is found by its path, so folders only organize. The
pictures, sounds, effects and keys the engine itself asks for are named by the settings, under
`interface` and `controls`. What players keep names a file by the path it was made at, which the file
states as its `id` once it is anywhere else: the editor writes it as it moves or renames a file, so
what a player holds of it stays theirs, and no two files go by one. The server loads the folder at start and serves it; clients sync it and keep
it on the device; the same binaries run any folder that fits their build.

The editor edits the folder in place: every edit is on disk as soon as the loader finds the game reads
with it, and nothing is saved by hand. Undo goes across every file and outlives the session, for as
long as no other program changed what a step wrote; where one did, what it wrote stands. The editor
plays the game through the two game binaries it finds beside itself (or in the folder given with
`--binaries`), and a restart plays the same character on, standing where they stood, in the game as it
has become. What the editor remembers of a game, its undo history among it, lies in the user's own
folder and never in the game's. Its window shows one page at a
time under its tabs. Beside it stands a list of one kind of thing, reached through seven sections
(World, Creatures, Items, Abilities, Story, Look & sound, Game), where each thing goes by the name
players read and the folders things lie in are their groups. `Ctrl P` searches everything: what
things are called, every setting and field, every text a player reads, every row and step that names
something, and what the window can do, each opened right where it stands. `F1` lists every key.
Several things of one kind marked together are one page, whose edits reach every one of them in one
undo step, a change like `+20%` working out each by its own number. What every thing of a kind
starts from has a page of its own under *Game › Defaults*, which counts how many take each value.
Whatever names another thing is picked from one list, whose first line makes a new one there and
then. Art comes in as glTF: a `.glb` with no joints dropped on the window becomes a prop beside its
pictures, and one dropped onto a model keeps the cues that still fit the new rig. When another
program saves the model of a prop, the editor puts back what that program lost, says what changed,
and signs the model as its own again.

A file holds only what is special about its thing. What every npc starts from is stated once, in
`starter/default.npc.json`, and so for each kind that has such a default file, and for the settings and
the messages (`starter/default.settings.json`, `starter/default.messages.json`). A thing may also be
based on another of its kind, naming its path as `based_on`, and then states only what differs from
that one, which itself is based on nothing. The three are laid over one another: a group of fields,
such as an npc's stats, field by field, and any other value whole. `null` takes a value away. What only
the thing itself can say, such as its name and its look, no default file may state: a thing that lacks
it keeps the game from starting, and the load names every one. The editor opens such a game all the
same.

What is too small for a file of its own is a row of a table of `rules.json`: the rarities, the item
categories, the sets of sounds, the ways to work, the kinds of damage, skill and status, the stances,
the emotes, and the looks and card styles several things share. A row goes by its `word`, unique in its
table, and that word is what every other file names it by. The rarities stand from the most common to
the rarest. A row players keep something of states as its `id` what they know it by, once its word is
another.

What the game can remember of a character, its memories, are such rows too, in as many lists as the
game likes: each `<name>.memory_list.json` has the `memories` of a storyline, of a place or of the whole
game. A memory's word is unique in the whole game, so it may move to another list and nothing that
names it changes.

A text that mentions a thing of the game holds a reference to it, and players read the thing's own name
there: `Take it to <ref>town/smith.npc.json</ref>.` A row goes by its place in the rules
(`<ref>rules.json/damage_types/fire</ref>`), and a place whose name an area shows by the area and that
name (`<ref>wilds.area/Stillquay</ref>`). Where the name itself doesn't fit the sentence, the thing states
the form that does beside its name, under a word of the game's own (`"forms": { "many": "wolves" }`), and
the text asks for it: `Hunt three <ref>wilds/wolf.npc.json, many</ref>.` A name may refer to another
thing in the same way. A reference to nothing, or to a form or a place the thing doesn't have, keeps the
game from starting, and the load says which text holds it. In the editor a `{` typed in a text offers
everything there is to name.

What a thing does stands in its own file as its `script`: nodes, each under a key of its own, that lead
to each other. A trigger says when the script begins (`when_used`, `when_talked_to`, `when_hit`, `every`
so many seconds, and so on), and a script has as many as it needs. A step is one thing done (`damage`,
`give`, `dialogue`, `move`). `to` names the node each of a node's ways out leads to: `next` as it is done,
`if_unable` where a step can fail, `yes` and `no` of an `if`, each answer of a `dialogue`. Any number of
ways may lead to the same node, and the script ends at one that leads nowhere. What holds for as long as
the thing lasts (a boost, a ward, a shield) is no step but a row of `while_active`.

Where a step takes a number or someone it takes a formula: a number as it stands, or what the game is
asked as the step is done. The thing itself goes by a word of its kind: `creature`, the `user` of an item
or a skill, the `bearer` of a status, the `sender` of a command. What a trigger or a step learns it hands
on as a value, such as who was hit and how hard: `reads` names the values a node reads, each with the
node that hands it on and what that one calls it, and its formulas read them by those names. A node reads
only what every way there has handed on, and the load says where one doesn't.

```json
{
  "script": {
    "nodes": {
      "when_used": { "when_used": {}, "to": { "next": "swing" } },
      "swing": { "animate": { "move": "attack" }, "to": { "next": "damage" } },
      "damage": {
        "damage": {
          "who": { "type": "value", "value": "target" },
          "type": "slashing",
          "amount": { "type": "stat", "stat": "damage" }
        },
        "reads": { "target": { "when_used": "target" } }
      }
    }
  }
}
```

A script's `layout` holds where each node stands on its diagram and how the wires are bent, by the nodes'
keys. The game never reads it.

What several things do alike is a routine, a file of its own (`<name>.routine.json`) holding a script and
rows of its own, and what it `asks` of whoever uses it, which its triggers hand on. A thing names the
routines it uses under `routines`, each with what it fills in. A routine may also be a part of a script:
the step `run` goes through it from its `when_run` and then goes on, unless a step of the part can't be
done and leads nowhere for it, which ends the whole script. A creature's `skills` list what it can do in
the order it prefers them, each with `when` it may be used, and the step `use_skills` uses the first that
can be. A mistake in a script is told at its node: the file, the node by its key and the value.

A content deploy needs no client build: the server restarts on the new folder, and players reconnect,
sync the changed files and rejoin.

## Running a game

Every binary reads its settings from the environment, `game-server` and `game-client` over a `rift.env`
file beside them. Each setting is required unless it says otherwise, and a binary refuses to start
without one.

- **`game-server`** reads `RIFT_GAME_SERVER_*`: where it listens (`BIND`, `PORT` for HTTP, `UDP_PORT`
  for play), the address players reach the machine at (`PUBLIC_IP`), the game
  folder (`CONTENT_DIR`), `MAX_CLIENTS`, how many instances of the game's instanced areas it runs
  at once (`MAX_INSTANCES`), `CHARACTER_SPAWN_POLICY` (`map` or `dist`), `CHARACTERS_IMMORTAL`,
  `DAYLIGHT` (`turning`; `still`, which holds the game's day at its start hour for tests that
  compare how the world looks; or `fixed`, which holds it at `HOUR`), `HOUR` (0 to 24, needed by
  `fixed` and optional for `turning`, whose day then starts from it), `WEATHER` (`turning`,
  or `still`, which holds every area's weather at its first spell), `DAILY_RESET_UTC_HOUR`, `AUTH` (`oidc`, or `fake`, which takes a token's claims without checking
  its signature, so an unsigned JWT signs in any account), `TEST_CHARACTERS`, `EXIT_ON_STDIN_EOF`,
  where the game is saved (`STORE`: `postgres://…` for a database server, or `sqlite://…` for a
  file, in which it makes its one table when there is none), how many seconds it plays on between
  two saves (`CHECKPOINT_EVERY`), the folder it keeps what it works out from the game's content in
  and the most that may hold, in bytes (`DERIVED_DIR`, `DERIVED_MOST`), and, optionally, `RNG_SEED`. Started on port 0 it picks free
  ports, and prints them on stdout once players can connect. It does not start when it cannot
  reach its store, and refuses a sign-in whose saved character it cannot read (see
  [pushing the records](#pushing-the-records)). It saves every account and character as they stand at each save, and once more
  when it is told to stop, trying again for as long as its store refuses; told to stop a second
  time, it stops with what was not written named in its log.
- **`game-client`** reads `RIFT_CLIENT_*`: the game server (`GAME_SERVER_URL`),
  `AUTH`, `PROFILE_DIR`, the most in bytes the profile keeps of what the client works out from the
  game's content (`DERIVED_MOST`), `STRICT_SETTINGS` (whether the player's settings must be saved in the
  profile and read whole, the client panicking where they don't rather than starting on defaults),
  `EXIT_ON_STDIN_EOF` and, optionally, `ACCESS_TOKEN`, `PROBE` and where
  releases are published (`RELEASES_URL`, as the web-server's `DOWNLOADS_URL`), which it updates
  itself from. It sets `UPDATED_FROM` itself, on the start after an update.
- **`web-server`** reads `RIFT_WEB_SERVER_*`: `BIND`, `PORT`, `REDIRECT_URI`, the game server as
  game clients reach it (`GAME_SERVER_URL`) and as it reaches it itself
  (`GAME_SERVER_INTERNAL_URL`), the release whose game client its downloads offer
  (`DOWNLOADS_URL`, `RELEASE`), and the folder of videos its landing page shows in a gallery (`PREVIEW_VIDEO_FOLDER`), in the order of their file names, each titled after its name less a leading number. Its
  downloads are each platform's `game-client` archive of that release, remade with a `rift.env`
  beside the client, both in a folder named after the game: extracted, it plays. That `rift.env`
  points the client at its game server, at its releases, and at the sign-in pages in
  `RIFT_WEB_SERVER_DESKTOP_AUTH_*` (`CLIENT_ID`, `AUTHORIZATION_URI`, `SIGN_UP_URI`, `TOKEN_URI`).
  The site is named after the game its game server serves.

### Protocols

The runtimes know no infrastructure, only protocols:

- **Sign-in is OpenID Connect.** `RIFT_AUTH_*` names every endpoint: `ISSUER`, `CLIENT_ID`,
  `JWKS_URI`, `TOKEN_URI`, `AUTHORIZATION_URI`, `SIGN_UP_URI` (a page that takes the same
  authorization request but asks for a new account), `END_SESSION_URI` and, optionally, `ACCOUNT_URI`.
  Each binary reads the ones it uses. A token is taken when its audience holds the client or the
  client is its authorized party, and an account is named by `preferred_username`, else `name`, else
  `sub`.
- **Play is netcode over UDP.** A client posts its access token to the game server's `/session`,
  with the build and the content it runs and the character it plays, and gets a connect token for
  `PUBLIC_IP` and one of its UDP ports (`UDP_PORT` and the ports after it, one for every 1024 of
  `MAX_CLIENTS`), good for one connection within half a minute;
  the connection is encrypted, and ends once it falls silent for a few seconds. Whatever stands
  between players and the server must pass those UDP ports through as they are. A sign-in whose
  saved character the server cannot read is answered 503, and gets no character in its place.
- **Metrics** are served in the Prometheus exposition format at `/metrics`, and **profiles** in pprof's
  format at `/debug/pprof/profile?seconds=N` (CPU) and `/debug/pprof/heap`, on Linux and macOS. Both
  servers serve them beside their own routes. The game server's tell how saving goes:
  `rift_last_checkpoint_timestamp_seconds`, the last save that worked and the one to alert on,
  `rift_records_unwritten`, what stopping right now would lose, `rift_checkpoints_total` by
  `outcome`, `rift_checkpoint_duration_seconds`, `rift_checkpoint_records_written_total`, and
  `rift_sign_ins_total` by where each `character` was found (`in_play`, `saved`, `refused` when
  the account may not play it, or `unreachable` when it could not be read).
- **Logs** go to stdout.
- **The probe.** A game client started with `RIFT_CLIENT_PROBE=<host:port>` connects there and
  answers questions about what it shows, one JSON line each: a frame's snapshot, a picture of its
  window, or where the game's things are and how its ground walks. `rift ask <game>` answers the questions about the game
  itself the same way, without a client. The editor started with `--probe <host:port>` answers its
  own: a frame's snapshot (its input and interface, the regions of its window, its tabs, the list and
  the menu open, what its top bar and its line say, whether what was done is saved, every step that
  can be undone or done again in words, whether the game plays and how many edits it lacks, what its
  search box answers, the place its page was opened at, its stage and selection), a glance at its
  input or its stage alone, the rows of its list or its scene, where spots of the ground show in its window, its frames, and
  what it measured of itself. `rift schema probe` prints the protocol's schema. A program that answers a driver ends
  once the driver hangs up, as it does when its window is closed. An id a snapshot gives
  someone or something in the world is the server's, so it means the same to every client.
- **Test routes.** A game server with `TEST_CHARACTERS` set hands test characters out over
  HTTP, to whoever drives it: `/test/character` makes the asking account's next sign-in play the one
  the request holds, written and checked as a test character's file is, and tells, asked with a GET, how the test character that account plays stands, in the shape it takes one, so the same character can be played on, on another server; `/test/stage` has the character that account plays walk, fight, move, mount or dismount,
  tells its player a notice, and sets the day and the weather or returns them to how the server runs
  them.
  `rift schema server` prints their schema.

## Development

One-time setup:

- [Rust](https://rustup.rs/) — rustup installs the repo's pinned toolchain on first build
- `Xvfb` and a Vulkan driver with the `llvmpipe` software rasterizer (Mesa's lavapipe), for `just smoke`
- `perf`, for `just profile`
- `weston`, `Xwayland`, `xdotool` and a PulseAudio-compatible sound server, for `rift bench <game>`

Then:

```sh
just editor           # build editor, game-server and game-client, and open the editor
just editor ~/my-game # …on a game folder
just dist             # this machine's binaries, as a release lays them out, in target/dist
just dist target/dist profiling # …and game-server-profiling, on Linux
just bench            # the server bench on the generated game, in a few seconds
just lint             # rustfmt, clippy, the repo's own lints, and `rift check` on the editor's templates
just test             # every crate's tests
just smoke            # download the game client from the website, start it, and see it draw the game
```

Every recipe builds on the `dev` profile, made for iterating, and every recipe shares one build, so
switching between them rebuilds nothing. The binaries that ship are built on `release`: CI builds
them with `just archives`, the one way to a release asset. `just profile=release <recipe>` runs any
recipe on release, for an issue only the shipped build shows.

## Tests

`just test` runs every crate's tests, in seconds once built: unit and integration tests of the
engine's mechanics, the editor and the sign-in, none of which starts a server, a client or a window. A
test declares the small game it needs in code, with [`testkit`](testkit)'s `Game` (only the files it
reads, loaded through the engine's own loader), and plays it out in `testkit`'s `Sim`: a bare world
holding that game, stepped tick by tick through only the engine systems the test adds, in the
server's order. The sign-in is tested against a fake OpenID Connect provider run in the test itself.

The tests that draw need a graphics card, so `just test` and CI leave them out: `just test-gpu` runs
them on a machine that has one.

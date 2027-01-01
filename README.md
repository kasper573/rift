# rift

An opinionated mmorpg engine and editor, written in Rust on [Bevy](https://bevyengine.org/).

https://github.com/user-attachments/assets/3582fdd3-d0d6-4a77-b523-585c2f4fe85d

An showcase game is available to download and at http://k573.dev

## Features

- **World:** terrain sculpting and painting, liquids, weather, day and night.
  Roads, walls and buildings are generated from the lines and outlines you draw, not modelled.
- **Characters:** classes with levels, stats and skill trees.
  NPCs and creatures with stats, skills and loot.
- **Combat:** skills with ranks, range, area of effect, mana cost and cooldown. Status effects.
- **Items:** equipment, consumables, shops, gathering and crafting.
- **Quests:** objectives, rewards, reward choices, daily and timed quests, dialogue with player choices.
- **Multiplayer:** parties, friends, chat, trade, mail, a market, mounts and instanced areas.

Damage types, item rarities, key bindings and all text shown to players are defined by your game, not by the engine.
You supply the art: models and animations (glTF or FBX), images and sounds.

## Getting started

1. Download `editor`, `game-server` and `game-client` for your platform (Linux x86-64, Windows x86-64 or macOS arm64)
   from the [latest release](https://github.com/kasper573/rift/releases/latest) and extract them into one folder.
2. Run `editor` and choose **New game…**. You get a minimum viable starter game and will have to add content yourself.
3. Press `F5` or click the `Play` button to start playing.

> `F1` lists every keyboard shortcut.

## How the editor works

- Pages preview what they edit, live: a skill is cast, a creature animates, a building stands.
  The preview runs on the game's own rules and renderer, so a changed value shows its real effect immediately.
- `F5` starts your game locally on the real server and client.
  `F6` starts it ready to test what you are editing: on a skill's page, with that skill on your bar.
- Behaviour is a graph of triggers and steps, such as "deal damage" or "play a sound",
  with formulas like `damage(user) * power` for the numbers.
- Content inherits. Most types have defaults,
  and a creature, item or skill can be based on another and override only what differs.
- Changes are saved as you make them, undo history survives restarts,
  and the editor lists the game's errors as you work.

## Putting it online

- `game-server` runs the world from your game folder.
  It is authoritative: clients display what it decides and send it their players' actions.
  It saves to SQLite or PostgreSQL.
- `game-client` is what players run.
  It downloads the game's content from the server and can update itself when the server moves to another release.
- `web-server` hosts the game's website, where players sign in and download a client configured for your server.

`game-server` and `game-client` read their settings from a `rift.env` file beside them, or from environment variables;
`web-server` reads environment variables only.
Settings have no defaults: a program that lacks a required one exits and names it.
Hosting a public server requires system administration experience.

<details>
<summary>Example <code>rift.env</code> for a server and a client on one computer</summary>

Put the file in a folder with `game-server`, `game-client` and your game folder, here named `my-game`.
Start `game-server`, then `game-client`.

```sh
RIFT_GAME_SERVER_CONTENT_DIR=my-game
RIFT_GAME_SERVER_BIND=127.0.0.1
RIFT_GAME_SERVER_PUBLIC_IP=127.0.0.1
RIFT_GAME_SERVER_PORT=7300
RIFT_GAME_SERVER_UDP_PORT=7301
RIFT_GAME_SERVER_MAX_CLIENTS=8
RIFT_GAME_SERVER_MAX_INSTANCES=8
RIFT_GAME_SERVER_AUTH=fake
RIFT_GAME_SERVER_STORE=sqlite://records.sqlite?mode=rwc
RIFT_GAME_SERVER_CHECKPOINT_EVERY=30
RIFT_GAME_SERVER_DERIVED_DIR=derived
RIFT_GAME_SERVER_DERIVED_MOST=4294967296
RIFT_GAME_SERVER_CHARACTER_SPAWN_POLICY=map
RIFT_GAME_SERVER_CHARACTERS_IMMORTAL=false
RIFT_GAME_SERVER_DAYLIGHT=turning
RIFT_GAME_SERVER_WEATHER=turning
RIFT_GAME_SERVER_DAILY_RESET_UTC_HOUR=0
RIFT_GAME_SERVER_TEST_CHARACTERS=false
RIFT_GAME_SERVER_EXIT_ON_STDIN_EOF=false

RIFT_CLIENT_GAME_SERVER_URL=http://127.0.0.1:7300
RIFT_CLIENT_AUTH=fake
RIFT_CLIENT_PROFILE_DIR=profile
RIFT_CLIENT_DERIVED_MOST=4294967296
RIFT_CLIENT_STRICT_SETTINGS=false
RIFT_CLIENT_EXIT_ON_STDIN_EOF=false
```

`AUTH=fake` accepts any sign-in and is for testing only.
A public server sets `AUTH=oidc` on both programs and names its OpenID Connect provider in the `RIFT_AUTH_*` settings.

</details>

## Command-line tools

Each release includes `rift`, a command-line program that checks a game folder for errors (`rift check`),
renders parts of a game to images or video (`rift render`), benchmarks it (`rift bench`)
and load-tests a server (`rift loadtest`).
`rift --help` lists every tool.

## Releases

Every change that passes CI is released, tagged by date and commit, such as `2026.12.31-7e56b780`.
All releases are kept for two days, then one per day for thirty days, then one per month.

rift is in rapid development.
A release only opens games written for its own content version, which the editor's start page shows,
and may not load characters saved by an older release.

## Technical details

> All `UPPER_CASE` mentions below refer to environment variables.

### Network

- `game-server` listens on HTTP at `RIFT_GAME_SERVER_PORT` (sign-in, characters, content)
  and on UDP from `RIFT_GAME_SERVER_UDP_PORT` (play), both bound to `RIFT_GAME_SERVER_BIND`.
- One UDP port holds 1,024 clients. A higher `MAX_CLIENTS` takes consecutive ports, starting at `UDP_PORT`.
- `PUBLIC_IP` is the address clients are told to send UDP to.
- UDP traffic is encrypted (netcode, on renet2).
  However, `game-server` and `web-server` also serve plain HTTP, which a public server must put behind TLS:
  it carries sign-in tokens and the keys of the UDP encryption.

### Sign-in

- OpenID Connect with any provider, by authorization code with PKCE and no client secret.
- `game-server` verifies access tokens against the provider's keys:
  `RIFT_AUTH_ISSUER`, `RIFT_AUTH_CLIENT_ID`, `RIFT_AUTH_JWKS_URI`.
  An account is the token's `sub` claim.
- `game-client` signs in through the system browser,
  which the provider redirects to `http://127.0.0.1:<any port>/callback`.
  It reads `RIFT_AUTH_CLIENT_ID`, `RIFT_AUTH_AUTHORIZATION_URI`, `RIFT_AUTH_SIGN_UP_URI` and `RIFT_AUTH_TOKEN_URI`.
- `web-server` signs visitors in with its own `RIFT_AUTH_*` settings and `RIFT_WEB_SERVER_REDIRECT_URI`,
  whose path is `/auth-callback`.
  The client's settings above are its `RIFT_WEB_SERVER_DESKTOP_AUTH_*` settings,
  which it writes into the `rift.env` it hands out.
- A game's settings map token claims to roles, which its chat commands can require.
- `AUTH=fake` accepts unsigned tokens.

### Saved data

- `RIFT_GAME_SERVER_STORE` is a `sqlite://` or `postgres://` address.
  The server creates its one table, `records`.
- The server saves every `CHECKPOINT_EVERY` seconds.
  On a termination signal it saves, disconnects its players and exits.
- `rift records push` lists what of a store the current build can no longer read, and with `--write` drops it.
  Run it while no server uses the store.

### Game content

- `RIFT_GAME_SERVER_CONTENT_DIR` is the game folder.
  The server reads it at start, so a changed game takes a restart.
  `rift check <folder>` reports whether a folder loads.
- Clients download the game from the server and fetch only the files they lack.
- A build reads one content version. `game-server --build-info` prints the build and its content version.
- `DERIVED_DIR` caches what the server computes from the game, up to `DERIVED_MOST` bytes.
  The server creates it at start when it is missing.

### Monitoring

- Logs go to stdout and stderr.
  When players can connect, `game-server` prints one JSON line that starts with `{"ready":{"http":<port>,"udp":<port>}`.
  `rift schema server` prints its schema.
- A server that cannot open its store or load its game exits with code 2 and says why on stderr.
- `GET /health` on `game-server` answers `ok` once players can sign in.
- `game-server` and `web-server` serve `/metrics` in the Prometheus format,
  and on Linux and macOS `/debug/pprof/heap` and `/debug/pprof/profile`,
  on the same port as their public routes.
- `RIFT_GAME_SERVER_TEST_CHARACTERS=true` adds the `/test/*` routes, which hand out characters to automated tests.
  Set it to `false` on a public server.
- `rift loadtest` plays simulated players against a running server that has `AUTH=fake`.

### Distribution

- A release asset is `<program>-<platform>.tar.gz`, or `.zip` on Windows, with a minisign signature beside it.
  `release.pub` is the public key.
- A client can only play on a server of its own build.
  With `RIFT_CLIENT_RELEASES_URL` set, a client of another build downloads the server's build from `<url>/<build>/`,
  verifies its signature and restarts on it.
  GitHub serves releases in this layout at `https://github.com/kasper573/rift/releases/download`.
- `web-server` hands out the client of `RIFT_WEB_SERVER_RELEASE`, fetched from `RIFT_WEB_SERVER_DOWNLOADS_URL`,
  with a `rift.env` for your server.

# Using the game's MCP server

Tabletop Simulator 2.0 ships its own command line
interface and [Model Context Protocol](https://modelcontextprotocol.io/) server,
`tts`. It controls the running game. ttskit has no MCP server of its own, and
this page only points to the game's documentation. (ttskit is unofficial and
not affiliated with Berserk Games.)

## Where the official docs are

The game keeps its documentation next to the executable, in its install folder:

- `README-CLI.md`: setup, MCP registration for Claude Code and Codex, the
  credential file, discovery and workflows.
- `AGENTS.md`: instructions for AI assistants.

The default install folder is
`C:\Program Files (x86)\Steam\steamapps\common\Tabletop Simulator\`. If the game
is in another Steam library, right-click it in Steam and choose
**Manage > Browse local files**.

The per-user copy of the executable is `%USERPROFILE%\.tts\tts.exe`
(`~/.tts/tts` on macOS and Linux).

## For AI assistants

Before using the game's CLI or MCP server, read `README-CLI.md` and `AGENTS.md`
from the game's install folder. Then use the live command catalog for the
details (`tts --json commands --query <text> --summary`, or the `tts_commands`
MCP tool) rather than relying on ttskit's docs.

## The minimum to get started

- The game must be running with **Settings > Other > Tools > AI Assistant
  Access** enabled (the default).
- `tts mcp` is the MCP server; it talks to the client over stdio.
- `tts mcp --print-config` prints a client configuration.

## How it fits ttskit's workflow

ttskit works on files: unpack and pack saves, lint them, build images and manage
the Steam Cloud. The game's CLI and MCP server do everything in the running game,
for example loading a packed save (`saves.load`), pushing scripts (`scripts.set`,
then `scripts.reload`), running Lua (`lua.run`) and checking Lua
(`scripts.check`).

The game's new script editor (Project Folders, script formats, the Library of
shared code, debugging) is described in
[The Tabletop Simulator 2.0 script editor](tts-script-editor.md).

## Practical notes

Things found while using the CLI that its help does not make obvious.

### Calling it

- `tts --json <command>` prints one JSON envelope: `state` (`succeeded`,
  `failed`, ...), `result` and `error`. Global flags such as `--json` go
  before the command.
- Commands without a CLI wrapper run as `tts --json call <api.name> --args '<json>'`.
  Windows PowerShell 5.1 mangles double quotes inside arguments to native
  programs, so the JSON arrives broken (`Unexpected positional argument`).
  Use `--args-file <file>` or pipe the JSON into `--args-stdin` instead.
- Searching the catalog needs the game's own words: `commands --query
  screenshot` finds nothing, `--query capture` finds `view.capture`.
- Some lists are paged: `settings list` returns 100 of about 700 settings
  plus `nextOffset`; pass `{"offset": N}` to get the rest.
- `saves save` writes only into a folder that exists under `Saves`
  (`folder_not_found` otherwise); create the folder first.
- Lua runtime errors and Project Folder messages go to chat's **system**
  channel: `tts call chat.read --args '{"channel":"system"}'`. The default
  (game) channel and `tts logs` do not show them. Chat history is paged from
  the oldest message: read `total` first, then pass an `offset` near it.
- `events read` is paged from the oldest event too; follow `nextCursor`
  until `latestCursor`. Old events are evicted (`gap: true`).
- `lua run` code has no `require`; it runs in the target script's
  environment and can read its globals.

### Screenshots

`tts camera capture <file.jpg>` saves what the game shows, menus and UI
included, also at the main menu. The path is positional; `--max-width`
(320 to 1920, default 1280), `--quality` and `--overwrite` are optional. The
MCP tool `view.capture` returns the image directly. It fails with
`player_required: The local player has no active pointer.` while the local
player has no seat, for example in a hotseat game before a colour is chosen.

### Driving the menus

- `menu list` names the destinations (`Scripting`, `Games`, `settings:GAME`,
  ...); `menu open <id>` opens one.
- `menu inspect --scope foreground --actionable-only` lists the controls of
  the frontmost window with an `id` and a `revision`, plus a `snapshot` id.
  `menu act <id> <action> --snapshot <s> --revision <r>` operates one
  (`activate`, `set --value <json>`, `select`, `scroll-item`, `context`, ...).
  Inspect again after every action: snapshots and revisions go stale.
- Labels are localized and can change between game versions. Prefer the
  structure where possible: control kind, `styleTarget.variant` (`primary`
  for a dialog's default button), the order of items.
- Right-click menus (for example in the script editor's file tree) do not
  appear in `menu inspect`. Take a screenshot to find the item, then use
  `input sequence` (`tts call input.sequence`) with normalized coordinates:
  move in one step, press in the next (hold 50 to 100 ms), release in a
  third. Dialogs opened that way show up in `menu inspect` again.

### Starting sessions

- `tts session start --mode singleplayer` (or `hotseat`, `host`) works only
  from the main menu; then read `tts status` until `phase` is `ready`.
  `tts session leave --confirm` goes back to the main menu.
- **Hotseat:** `session start --mode hotseat --players 3` reaches `ready`
  within a second, but the table is not usable yet. The game then asks each
  player in turn for a name (a text field preset to "Player N", Cancel,
  Confirm) and a seat colour (`Black (Game Master)`, `White`, `Red`, ...),
  so three players means six dialogs. Handle them with `menu inspect` and
  `menu act`. Afterwards `players list` shows every player with the same
  Steam ID; only the player whose turn it is has `local: true`.
- `session start --help` says `--players` takes 2 to 10, the command's JSON
  schema says 2 to 16.
- `saves load` replaces the current table but keeps the session: in a
  hotseat game, the players, names and seats survived several loads.
- Leaving a session overwrites `Saves\TS_AutoSave_LastTable.json`, the "Last
  Table" entry under Games > Recent, with the table being left, even an
  empty one. Leave from the table you want to find there again. The game
  also autosaves every few minutes, rotating through `TS_AutoSave.json`,
  `TS_AutoSave_2.json` and `TS_AutoSave_3.json`.

### Steam Cloud and Workshop

The game has its own Steam Cloud commands, overlapping with `ttskit cloud`:
`cloud.list`, `cloud.upload` (one local file up to 100 MiB into an existing
folder; returns the shared URL once the upload completes), `cloud.delete`,
`cloud.move`, `cloud.folder-create`, `cloud.folder-delete` and
`cloud.folder-move`. Changes need the `revision` (files) or
`foldersRevision` (folders) from `cloud.list`, deletions also
`confirm: true`. Unlike `ttskit cloud`, they need the game running.

- `cloud.list` returns `folders`, quota (`totalBytes`, `availableBytes`),
  `uploading`, and per file `id`, `name`, `url`, `size`, `date`, `folder`
  and `revision`. It is paged (`limit` up to 200).
- Nested folders are listed with a backslash (`Game\decks`), but
  the `folder` filter accepts only forward slashes, and `Game/decks` is
  reported as `folder_not_found`. List a nested folder with
  `{"folder": "Game", "recursive": true}` and filter the result instead.
- Only listing was tried; uploads and deletions were not.

Workshop: `workshop.list` / `workshop.load` (installed mods),
`workshop.owned` (your published items), `workshop.publish` and
`workshop.update` (the normal uploader; never repeat one after a timeout,
read `workshop.status` instead). Not tried.

## Last verified

Game v20.0.6, CLI 1.1.0, protocol 1, December 2026, for calling the CLI, chat
channels, `settings list` paging, `saves save` folders, screenshots and the
`cloud.list` folder filter. The notes on menus, hotseat and autosaves date from
v20.0.2 (public beta). If the game's files are missing or say something different, they win and
this page needs an update.

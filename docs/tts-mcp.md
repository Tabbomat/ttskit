# Using the game's MCP server

Tabletop Simulator 2.0 (currently a public beta) ships its own command line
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

## Last verified

With the 2.0 public beta, CLI 1.1.0, protocol 1, December 2026. If the game's
files are missing or say something different, they win and this page needs an
update.

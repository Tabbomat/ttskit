# ttskit for AI agents

Notes for AI assistants with a shell (Claude Code, Codex and similar) that use
the `ttskit` command line tool. `ttskit --help` and `ttskit <command> --help`
are the reference for every flag; this file covers what the help does not.

ttskit is an unofficial toolkit for Tabletop Simulator mod development, not
affiliated with Berserk Games.

## What it does and does not do

- `ttskit save`: unpack a save into files, pack it again, lint it, diff two
  saves, check, download, rewrite or rehost its asset URLs. Local files only;
  no game, no Steam (except `save rehost`).
- `ttskit image`: inspect, check, convert, resize, optimize and quantize
  images, build and split deck sheets, run the project's image pipeline.
  Local only; needs a build with the `image` feature (the release builds have
  it).
- `ttskit cloud`: list, upload, share, delete and sync the game's Steam Cloud
  files. Needs the Steam build and a running Steam client.
- Not the running game. Loading saves, running Lua and inspecting the table
  are done with the game's own CLI and MCP server: see
  [docs/tts-mcp.md](docs/tts-mcp.md).

## Workflows

Edit a save:

```
ttskit save unpack mysave.json -o mymod     # scripts, UI, state, objects as files
# edit the files in mymod/
ttskit save pack mymod -o mysave.json --force
ttskit save lint mysave.json                # exit 3: findings to look at
# load mysave.json in the game
```

`save lint` and `save diff` read save files, not unpacked directories; pack
first. See [docs/pack-layout.md](docs/pack-layout.md) for the unpacked layout.

Images (rules in `[[image.pipeline]]` of `ttskit.toml`):

```
ttskit image check assets/
ttskit image build --dry-run --json
ttskit image build
```

Steam Cloud (project config `ttskit.toml`):

```
ttskit cloud status assets/ --json          # exit 3: not in sync
ttskit cloud sync push --dry-run --json
ttskit cloud sync push --yes
```

## Conventions

- `--json`: one JSON document on stdout, nothing else on stdout. Keys are
  snake_case. Every command that reports a result has it, except
  `completions` and `cloud manifest` (which prints the stored manifest, JSON
  by default).
- stderr: errors (`error: ...`), warnings, progress and confirmation prompts.
  Never parse it as data.
- Destructive commands (delete, overwrite, prune, upload) are a dry run or ask
  first. Pass `--dry-run` to see the plan (in the JSON too), then `--yes` (or
  `--force` for `save pack` / `save unpack`) to carry it out. Without a
  terminal, a command that would ask fails instead; pass `--yes` or
  `--dry-run`.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. A dry run that would change something is a success too. |
| 1 | Failure: the command could not do its job. The error is on stderr. |
| 2 | Usage error: unknown command, bad or conflicting flags. |
| 3 | Ran fine and found something: `save lint` findings, `save diff` differences, dead URLs in `save check-urls`, failed downloads in `save fetch-assets` and `save rehost`, `image check` findings, `cloud status` not in sync. |

With `--json` the exit code is the same as without it, and an error still
goes to stderr.

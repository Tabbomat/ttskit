# The Tabletop Simulator 2.0 script editor

Notes on the scripting editor ("Script" window) of Tabletop Simulator 2.0, gathered by driving the game through its own CLI (`tts`) and by
comparing the save files it writes. Most of this is not in the game's
`README-CLI.md`, `AGENTS.md` or the in-game documentation. ttskit is unofficial
and not affiliated with Berserk Games; the game's own files and the live
command catalog win where they disagree with this page. See
[Using the game's MCP server](tts-mcp.md) for the CLI itself.

Paths below are relative to the game's user folder,
`Documents\My Games\Tabletop Simulator` on Windows.

## Summary

- The editor shows a mod's scripts as a tree of files. It splits bundled
  scripts (luabundle / VS Code plugin, Atom `#include`) into their modules and
  bundles them again on save.
- Three **script formats**: Default (Lua's own `require`, dotted module names),
  Legacy (VSCode) and Legacy (Atom). Existing bundled mods are legacy; the
  editor offers to convert them.
- A **Project Folder** maps a mod's scripts to ordinary files in a folder of
  your choice (a git repository, say). This is the intended way for external
  editors and AI agents to work on scripts.
- The **Library** holds versioned, reusable script folders. Importing one
  copies it into the mod: the mod carries its own copy, players need nothing.
- Saves gain new fields: a top-level `ProjectURL`, `LuaProject`
  (`{"Format": "Default", "Hash": "...", "Files": {...}}`, top-level for
  Global and per object) and a top-level `VisualUI` for the new UI Builder.
  `ttskit save unpack` and `save pack --keep-eol` round-trip all of them byte
  for byte.
- Scripts in saves written by 2.0 use LF line endings.
- Lua errors and Project Folder messages go to chat's **system** channel
  (`tts call chat.read --args '{"channel":"system"}'`) and to the Script
  window's status bar, not to the game channel or `tts logs`.

## Folders on disk

Under `Mods\Scripting`:

| Folder | Contents |
| --- | --- |
| `Library` | Libraries: `Library\<folder>\<name>\<version>\` with a `manifest.lua` and the module files. |
| `Developer` | Editor macros ("Lua actions"): `built-in.lua` (read-only examples), `actions.lua`, `recorded_macro.lua`. |
| `Backups` | Automatic script backups, one JSON file each (`yyyyMMdd-HHmmss-fff.json`). |
| `Mirror` | Target of the File Mirroring setting (empty while it is off). |

A Project Folder must be outside `Mods\Scripting`.

## Script formats

The editor setting `local.ide.script_format` ("Script format", default
`Default`) chooses the format for *new* mods. Its help text: "Default is
recommended for having correct Lua behavior."

| Format | `require` | How it is stored |
| --- | --- | --- |
| Default | Lua's own `require` semantics: a module runs once, one returning nothing loads as `true`, requiring a module that is still loading is an error. Module names use **dots** (`require("lib.colors.hex")`). | A luabundle-style wrapper (`-- Bundled by luabundle {"version":"1.6.0"}`) with dotted module names, plus `LuaProject` with `Format: "Default"` (top-level for Global, on the object otherwise). |
| Legacy (VSCode) | "As the VS Code extension bundles files": module names as written, slashes allowed (`require("lib/colors/hex")`); in a circular require the closing `require` gets `nil`. | The luabundle wrapper as written by the bundler (version string kept). No `LuaProject` field. |
| Legacy (Atom) | `#include` pastes the file in place. | As the Atom plugin wrote it. |

What was observed:

- A Global script bundled by luabundle 1.7.0 with slash names
  (`__bundle_register("src/cards", ...)`) is shown as a tree of modules
  and stays in that format. Saving it again from the game writes the same
  bundle with the same modules in the same order; the only change is that
  CRLF inside module bodies becomes LF.
- When a plain (unbundled) object script gains a `require` through its
  Project Folder, the game bundles it itself in the Default format: wrapper
  header `luabundle 1.6.0`, module names with dots
  (`my-lib.colors.hex`), and `LuaProject = {"Format": "Default", ...}`.
- In a Default-format script, `require("lib/colors/hex")` fails with
  `module 'lib/colors/hex' not found: module names use dots (require "lib.colors.hex")`.
  The failure stops the whole object script (its `onLoad`, `onSave` and
  globals are missing). The error appears in chat's system channel and in
  the Script window's status bar, not in the game channel or `tts logs`.
  Use dotted names in code that should work in both formats; a Legacy
  (VSCode) bundle accepts whatever spelling its bundler registered.
- A plain script (not bundled) has no `require` at all: calling it fails
  with `attempt to call a nil value`. The same holds for code run with
  `tts lua run`.
- A legacy script gets a **Convert & Save** button (title bar). The
  confirmation lists what becomes a module and how many `require` calls are
  rewritten. Converting makes a backup first, turns included files into
  modules (or pastes them in where they cannot be modules: included more than
  once, inside a function, with a top-level `return`, sharing locals),
  renames modules to dotted names and rewrites the `require` calls to match.
  The scripts must be stopped first. Converting a luabundle Global with 72
  modules rewrote 239 `require` calls, registered every module under its
  dotted name, added a top-level `LuaProject` and saved the mod file at once;
  the mod ran unchanged afterwards.
- Bundles written by `ttskit save pack --include` are in the Default format:
  the luabundle first line, dotted module names, every literal `require`
  rewritten to match, and `LuaProject` with the hash. With
  `--lua-format legacy` they use the editor plugins' registry with names as
  written and no `LuaProject`, so the game treats them as Legacy (VSCode).
- The editor splits a bundle into its modules only when the first line starts
  with `-- Bundled by luabundle`. Any other first line shows the whole bundle
  as one file, and adding a `require` there makes the game bundle it a second
  time. Both `ttskit` formats write that line.
  See [pack-layout.md](pack-layout.md#bundling).
- `ttskit save unpack --split-modules` splits bundles (Default ones
  included, with the files of `LuaProject.Files`) into `script.lua` and a
  `modules/` directory, much like the game's Project Folder export; `save
  pack` bundles them again. See
  [pack-layout.md](pack-layout.md#splitting-bundles-on-unpack).

### `LuaProject`

```json
"LuaProject": {
  "Format": "Default",
  "Hash": "5c0ce33f6f2dd8fa4f424fd4e550bbef",
  "Files": { "my-lib/manifest": "return {\n    name = \"my-lib\", ... }" }
}
```

- `Files` maps file paths (slashes, no extension) to source text. It holds
  the script's files that no literal `require` reaches, such as a library's
  `manifest.lua`; those are registered in the bundle as well. A file only
  reached through `pcall(require, "...")` counts as unreached. When every
  file is required, `Files` is absent or nearly empty.
- `Hash` guards the format. It is the first 16 bytes of the SHA-256 of
  `LuaScript` (its UTF-8 text exactly as stored, line endings included),
  as 32 lowercase hex digits. `Files` is not part of it. Checked on
  every Default-format script in the saves at hand and on new ones made
  through a Project Folder (v20.0.2 and v20.0.6). If `LuaScript` is changed
  outside the Script window and `Hash` no longer matches, the game prints on
  load: "*name*'s script was changed outside the Script window (by the VS
  Code extension, setLuaScript, or a version of the game without script
  projects), so it runs with its legacy require again. Convert it in the
  Script window to use Lua's own require." The script still runs: legacy
  `require` finds the modules under the names the bundle registers. A
  `scripts set` from the CLI has the same effect.
- A script written outside the game runs with Default semantics (a circular
  `require` is an error: `loop or previous error loading module 'lib.a'`)
  when all three hold, for Global and for objects alike:
  - `LuaProject.Format` is `"Default"`,
  - `Hash` matches `LuaScript`,
  - the first line of `LuaScript` starts with `-- Bundled by luabundle`.
    The version in it does not matter (`1.7.0` works too). A bundle with any
    other first line, such as `-- Bundled by ttskit`, runs with legacy
    semantics, silently: no message in chat.

  What does not matter: the rest of the prelude (ttskit's own prelude works
  under the luabundle header), `(nil)` or `(require)` as `superRequire`,
  the order of the modules (`__root` first or last), and CRLF line endings.
  A plain table save writes such a script and its `LuaProject` back
  unchanged.
- Quirk: loading a save whose Global has an empty `LuaScript` and no
  `LuaProject` kept the previous table's Global `LuaProject` (with its
  `Hash`), and the next save wrote it next to the game's template script.
- After an outside edit, the game treats `LuaScript` as the truth: a plain
  table save writes all three fields back unchanged, and a Project Folder
  export writes module files from the bundle, not from the stale `Files`.
- Legacy scripts have no `LuaProject`. A Global that was never converted
  has none, even after saves from a Project Folder.

For ttskit this means: a tool that edits a Default-format script keeps it in
the Default format only if it writes the new `Hash` as well; otherwise the
script is demoted to legacy `require` until it is converted again in the
Script window. `ttskit save pack` writes the Default format with
`--include` and refreshes the `Hash` of every Default-format script it
packs (see [pack-layout.md](pack-layout.md#luaproject)).

## Ways to edit scripts outside the game

| Way | How | Notes |
| --- | --- | --- |
| Project Folder | `tts call project.link`, then edit files, then `tts call project.save-and-play` | Recommended by the game's docs. Per mod, remembered per computer by its `ProjectURL`. |
| File Mirroring | Editor setting `local.ide.file_mirroring` | Writes the open mod's scripts into `Mods\Scripting\Mirror` as a mod loads; Save & Play reads them back. Makes the Script window read-only. |
| External editor API | Setting `local.other.external_editor_api` ("External Lua Editor", on by default) | The old Atom / VS Code plugin protocol. While an external editor is attached the Script window is read-only. |
| `scripts set` | `tts call scripts.get`, then `scripts.set` with its revision, then `scripts.reload` | Quick, throwaway changes. With a Project Folder linked, its files replace the change at the next load. |

### Project Folder in practice

`project.link` with an empty folder wrote:

```
tts-project.json
Global/global.lua            Global's root script
Global/global.xml            Global's XML UI
Global/src/*.lua             one file per bundled module, by module path
Global/my-lib/**/*.lua       a nested module folder
Flex Table Control · bd69bd/Flex Table Control · bd69bd.lua
```

```json
{
  "projectUrl": "https://example.com/my-mod",
  "scripts": {
    "global": "Global",
    "bd69bd": "Flex Table Control · bd69bd"
  }
}
```

- Each scripted object gets a folder named `<name> · <GUID>`, mapped by GUID
  in `tts-project.json`. Only objects with a stored script get a folder;
  `scripts list` also lists objects whose scripts exist only at runtime.
- Files are written with LF. In a git repository the game offers to add a
  `.gitattributes` that keeps the script files LF (`keepLf`, default on).
- A new module file plus a `require` of it is enough: `save-and-play` bundles
  it into the script and restarts the mod. `savedToDisk: true` in the reply
  means the mod's save file was rewritten.
- `save-and-play` writes the mod's save file in place: the file the mod was
  loaded from. To experiment without touching a real mod, save a copy first
  (`saves save` into an *existing* folder under `Saves`; the folder is not
  created for you) and load that copy.
- The editor setting `local.ide.project_folder_runs` decides when saved file
  changes run: `OnRestart` (default; they go in while the scripts are
  stopped and run at the next restart or `save-and-play`) or
  `WhenFilesChange` (the mod restarts as soon as a file is saved).
- `project.unlink` turns the mapping off on this computer; the mod keeps its
  `ProjectURL` and the folder is left alone.
- `project.link` sets the loaded mod's `ProjectURL` at once (in memory); the
  next save of the table, by any means, writes it. Linking a second folder
  to the same mod replaces the URL.
- Every step is reported in chat's system channel, for example
  `Project Folder: 1 script taken from <folder>.`, `File saved to <path>`,
  `Saved the scripts to <save name>.`, `Restarted the mod from its scripts as
  edited.` Read it to see which save file `save-and-play` wrote.

## The Library

The Library is the editor's place for code shared between mods. It is a
**copy-in** model, not a link: a mod contains its own copy of a library
version, bundled like any other module.

### Layout

```
Mods\Scripting\Library\
  My Library\              a library folder ("Into:" in the dialogs)
    my-lib\            the library's name
      0.1\                 one folder per version
        manifest.lua
        chat\commands.lua
        ...
```

`manifest.lua` as the editor writes it:

```lua
return {
    name = "my-lib",
    author = "YourName",
    version = "0.1",
}
```

A library is identified by name *and* author: two libraries of the same name
by different authors are kept apart. A version must be usable as a folder
name.

### What the actions do

All of these are in the editor's file-tree context menus (right-click). Most
need the mod's scripts stopped (the Stop button).

- **Convert to Library...** on a folder inside a script: asks for name,
  author (default: the setting `local.ide.library_author`, else your Steam
  name), version (default `local.ide.default_library_version`, `0.1`) and the
  library folder. It copies the folder to
  `Library\<folder>\<name>\<version>\`, adds `manifest.lua` there **and** in
  the mod's copy, and marks the folder in the tree with its version.
- **New Version...** on the mod's copy: a library copy in a mod is read-only
  ("Library: make a New Version to edit").
- **De-link from Library**: turns the mod's copy back into an ordinary folder.
- **Import** (a button on a Library row, "Import into the chosen script") and
  **Update Mod to {version}** / **Update Mod from Library...** copy a version
  into a script or replace the mod's copy with another version. (Known from
  the editor's texts; not tried yet.)
- **Delete Version...** / **Delete Library...** move the files to `.removed`
  in the library folder. Copies already in mods stay as they are.
- The setting `local.ide.group_library_versions` shows each library's
  versions in a folder instead of one row per version.

### In the save

The library's files are bundled like any other modules, plus the manifest as
a module of its own, for example `__bundle_register("my-lib/manifest", ...)`
in a Legacy (VSCode) script. Nothing else marks a library in the save. So:

- **Distribution:** a published mod is self-contained. Players and hosts need
  no Library; nothing is downloaded at load time.
- **Other mods are not affected** by changes in the Library until you update
  them yourself (Update Mod / Import).
- **Several scripts** (Global and objects) that use a library each carry a
  copy, as with any bundled module.

### Without the editor

With a Project Folder, copying a version folder (with its `manifest.lua`)
into an object's script folder worked too: after `save-and-play` its modules,
manifest included, were bundled into the object's script. That object's
script was in the Default format, so its modules were registered with dotted
names (`my-lib.colors.hex`) and a `require("my-lib/colors/hex")` failed. A
library meant for both formats should use dotted names in its own internal
`require` calls too.

## Checking and debugging

- `tts scripts check` / `tts call scripts.check` checks every script with the
  editor's own type system in a few seconds, without running anything. Each
  diagnostic has a stable code (`TTS.MaybeNil`, `TTS.GlobalWithoutType`,
  `TTS.ArgumentMismatch`, `TTS.TypeChange`, `TTS.SetToNil`, ...), a
  `modulePath` (`null` for the root file) and an LSP-style range.
  `scripts diagnostics` returns what is already known without waiting.
- Type hints are comments: TTS style `local x = {} --: number[]`
  (`local.ide.declaration_style`, `local.ide.type_annotations`: TTS, LuaLS or
  both). The severity of each check is a setting, `local.ide.problem_*`
  (Off, Info, Warning, Error).
- **Runtime errors** are printed in chat's system channel, with the script
  name, position and a stack, for example
  `[Flex Table Control - bd69bd] Lua Error <onLoad>: ...:(1,24-42): boom in onLoad`,
  and shown in the Script window's status bar. The game channel and
  `tts logs` stay silent. After a reload, read the system channel
  (`tts call chat.read --args '{"channel":"system"}'`; it is paged, so read
  from `total` minus a few). `events read` only reports `table.loaded` and
  `scripts.loaded` (with a `scriptCount`), no errors.
- In the editor, F9 or a click in the gutter sets a breakpoint and Space
  suspends at the cursor.
- `local.ide.execution_mode`: `Default` runs scripts on the game's thread and
  moves them to their own thread the first time the debugger is used;
  `Debug` always uses their own thread; `ParityCheck` runs both and reports
  where they differ (slower; for testing).
- `local.ide.autoplay` (title-bar Autoplay button): whether a mod's scripts
  run as it loads. `local.ide.save_on_play`: Start and Restart first save the
  scripts into the mod's save file.
- Title-bar buttons: Restart (reset the table to the mod's save point and run
  from `onLoad`; the file is untouched), Stop (stop scripts to edit), Start
  (continue the stopped session without a reset, so `onLoad` is usually
  skipped), Suspend (pause for debugging), Save Project (write the scripts
  into the save file, leaving everything else in it as it was).

### The DAP debugger

`tts call debugger.status` reports a **Debug Adapter Protocol** endpoint:
`{"enabled": true, "running": true, "host": "127.0.0.1", "port": 41912,
"protocol": "dap", "maxClients": 1}` (the port may differ). Any DAP client
can attach over TCP (VS Code, or a short script; messages are JSON with a
`Content-Length` header). Observed with a minimal client:

- `initialize`, then `attach` with no arguments, then `configurationDone`.
  The adapter announces itself as MoonSharp 3.0 and prints each loaded
  source per script (`[Global] Loaded source 'Global'`, plus the built-in
  `JSON`, `Wait.collect`, `Vector` and `Color`).
- Capabilities: conditional breakpoints, evaluate for hovers, exception info,
  delayed stack trace loading, `source` requests; no function breakpoints,
  no `loadedSources`.
- `threads`: one DAP thread per running script (`Global`, then one per
  scripted object, named like `Main board - 7c3c8b`).
- `pause` on a thread stops it at its next Lua instruction (a `stopped`
  event follows once the script runs). `stackTrace`, `scopes` (Local,
  Closure, Global, Self) and `evaluate` work; `evaluate` reads values but
  "Dynamic Expressions cannot call functions". `continue` resumes; the game
  ran normally afterwards.
- The setting `local.ide.vs_code_debugging` is probably the switch for this
  endpoint (not tried).

## Backups

The editor backs up a mod's scripts every `local.ide.backup_interval_minutes`
(default 5) and before risky actions (convert, rename, delete, replace in
files, library import or update), keeping `local.ide.total_stored_backups`
(default 100). Each backup is a JSON file in `Mods\Scripting\Backups` with
`Mod` (the save file path), `ModName`, `Time`, `Reason`, `GlobalLua`,
`GlobalXml`, `GlobalProject` and an `Objects` list (`Guid`, `Name`, `Lua`,
`Xml`, `Project`). The Backups page in the editor restores them.

## Editor macros

Every top-level global function in a file under the `developer` folder (on
disk `Mods\Scripting\Developer`) is an *action*: it appears in the command
palette (Ctrl+Shift+P) and on the keymap page. A comment line `-- Action`,
`-- Action: Edit` (may edit text) or `-- Action: Move` (moves the cursor)
above the function marks its type. Actions use an editor API
(`get_selections`, `set_cursor`, `add_cursor`, `replace`, `line_count`,
`to_line_column`, `line_end`, ...); `built-in.lua` and `actions.lua` show
examples. Record a macro with Ctrl+Alt+R, play it with Ctrl+Alt+P. These
files belong to your computer, not to any mod.

## Driving the editor from the CLI

- `tts menu open Scripting` opens the Script window.
- `tts menu inspect --scope foreground` lists the title-bar buttons with
  their full tooltips, the file trees (`ScriptSolutionTree`: Global and
  objects, `developer`, Library) and the open file.
- Right-click (context) menus are **not** visible to `menu inspect`. Use
  `tts camera capture` to find the item, then `tts call input.sequence` to
  right-click and click it (normalized screen coordinates; hold the button
  for a step of 50 to 100 ms). Dialogs opened that way (Convert to Library,
  for example) are visible to `menu inspect` again.
- Library and convert actions silently do nothing while the scripts run;
  activate the Stop button first.
- All editor settings are `local.ide.*` in `tts settings list` (the list is
  paged: pass `offset`), readable and writable with `settings get` / `set`.
- The title-bar buttons keep their positions in `menu inspect` (Stop is the
  button whose tooltip starts with `Stop:`), but the window's layout changes
  between openings: the file tree scrolls, the Project Folder header comes
  and goes, an error bar appears. Take a new screenshot before every
  coordinate click.
- The `select` action of a `ScriptSolutionTree` took an index array but did
  not change the selection in a test; a right-click with `input sequence`
  selects the item under the pointer.
- Hover-only buttons (the Library row's Import button) did not appear for a
  synthetic hover: `input sequence` releases the pointer when it finishes.
- The Convert & Save confirmation is a normal dialog: `menu inspect` shows
  its text (read all of it with `menu read`) and its Cancel and
  Convert & Save buttons.

## The UI Builder (`VisualUI`)

Besides the legacy XML UI (`XmlUI`), 2.0 has a visual UI Builder (Modding >
UI Builder) and the `ui.authoring.*` commands. Attaching a document to
Global adds a top-level `VisualUI` to the save:

```json
"VisualUI": {
  "Document": {
    "format": "tts-ui", "version": 1, "id": "ui-...", "root": "root",
    "nodes": {
      "root": { "component": "tts.window", "props": { "title": "..." }, "children": ["content"] },
      "increment": { "component": "tts.button", "props": { "label": "+1" },
                     "events": { "activate": { "callback": "counterAdd" } } }
    }
  },
  "Placement": { "anchor": "center", "x": 0, "y": 0 }
}
```

- The document is a flat map of nodes (`component`, `props`, `style`,
  `children`, `events`); callbacks name Lua functions of the script it is
  attached to. Attaching never changes the Lua script;
  `ui.authoring.luaStarter` generates starter Lua as text.
- Workflow: `ui.authoring.read` (gives the draft `revision`),
  `ui.authoring.create` with a template (`blank`, `counter`, `form`,
  `inventory`, `window`, `settings`, `object-actions`, `round-tracker`,
  `style`), `ui.authoring.edit` with a JSON Merge Patch,
  `ui.authoring.validate`, then `ui.authoring.attachment` (gives the target's
  attachment revision) and `ui.authoring.attach` with both revisions.
  `ui.catalog` lists components and properties; it calls itself
  experimental until the creator release.
- Drafts can be saved to and opened from local `.tts-ui` files
  (`ui.authoring.save`, `ui.authoring.open`).
- `ttskit save unpack` keeps `VisualUI` inside `save.json`; the round trip is
  byte for byte.

### Compared with the legacy XML UI

Tested with the `counter` template next to an equivalent XML panel on the
same Global script, both buttons calling the same Lua functions:

| | Legacy XML UI | Visual UI |
| --- | --- | --- |
| In the save | `XmlUI`: one XML string (Global top-level, or per object) | `VisualUI`: a JSON document (flat node map) plus `Placement` |
| Look | Unity UI as declared: plain panel, default font, explicit colours | Built from the game's own components (`tts.window`, `tts.button`, ...): the same translucent window frame and fonts as the game's menus (probably also the player's theme colours; not tested) |
| Text | Literal | Can be a localization key with `localize: true` (the template's title is `ui.objects.digital.counter.name`, shown as "Counter") |
| Lua API | `UI.setXml`, `UI.setValue`, `UI.setAttribute`, ... | `VisualUI.setDocument(json, options)`, `VisualUI.setProperty(id, name, value)` (per player with `{player_color = ...}`), `VisualUI.setItems` for lists |
| Callbacks | `onClick="fn"`; `fn(player, value, id)` | `events.activate.callback = "fn"`; `fn(player, event)` with `event.id`, `event.value`, `event.key` (row in a list) |
| CLI | `ui list` / `ui activate` see the controls (`xml:0.10.0.2.1`, with `id` and text) | Not in `ui list` or `menu inspect`; see [below](#inspecting-and-operating-a-visual-ui) |
| Runtime changes | Not saved: the save keeps the XML as stored | Not saved: the document keeps its declared values (`"text": "0"` after counting to 2) |

Both can exist on the same script at once; `ui.authoring.detach` removes the
Visual UI and leaves `XmlUI` and the Lua script alone. Runtime state (the
counter's value) has to be kept with `onSave` and restored in `onLoad`, as
before. A mod that builds its XML from Lua in `onLoad` (`UI.setXml`)
replaces whatever `XmlUI` the save holds, so `scripts set` with a `ui`
value has no visible effect on such a mod.

### Inspecting and operating a Visual UI

`ui list`, `ui activate` and `menu inspect` do not reach Visual UI controls, but
there are other ways:

- The design (ids, components, labels, callbacks):
  `ui.authoring.attachment` with `{"target": "global"}` or a GUID, or
  `VisualUI.getDocument()` in Lua.
- Current values: `VisualUI.getProperty(id, name)` with `tts lua run`
  (`getDocument({runtime = true})` also includes runtime edits).
- Clicking: take a screenshot (`tts camera capture`), then `input.sequence` at
  the control's normalized position (move, press, release). This runs the
  callback. Nothing reports the positions, so they come from the screenshot.
- Calling the callback with `tts lua run` skips the UI, and you have to make up
  its `player` and `event` arguments.

## Last verified

Game v20.0.6, CLI 1.1.0, protocol 1, December 2026, for script formats,
`LuaProject`, Project Folder export and Save & Play, error reporting, the
debugger endpoint and the Visual UI (on Global). The Library, editor macros,
DAP stepping, context menus and backups date from v20.0.2 (public beta).

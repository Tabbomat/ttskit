# The Tabletop Simulator 2.0 script editor

Notes on the scripting editor ("Script" window) of the Tabletop Simulator 2.0
public beta, gathered by driving the game through its own CLI (`tts`) and by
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
- Saves gain two fields: a top-level `ProjectURL` and a per-object
  `LuaProject` (`{"Format": "Default", "Hash": "..."}`).
- Scripts in saves written by 2.0 use LF line endings.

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
| Default | Lua's own `require` semantics: a module runs once, one returning nothing loads as `true`, requiring a module that is still loading is an error. Module names use **dots** (`require("lib.colors.hex")`). | A luabundle-style wrapper (`-- Bundled by luabundle {"version":"1.6.0"}`) with dotted module names, plus `LuaProject.Format = "Default"` on the object. |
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
  The failure stopped the whole object script (its `onLoad`, `onSave` and
  globals were missing) and left **no message in chat or in `tts logs`**.
  Check with `tts lua run` (does a global the script sets exist?) after a
  reload. Use dotted names in code that should work in both formats; a
  Legacy (VSCode) bundle accepts whatever spelling its bundler registered.
- A legacy script gets a **Convert & Save** button. Converting makes a
  backup first, turns included files into modules (or pastes them in where
  they cannot be modules: included more than once, inside a function, with a
  top-level `return`, sharing locals), renames modules to dotted names and
  rewrites the `require` calls to match. The scripts must be stopped first.
- Bundles written by `ttskit save pack --include` use the luabundle registry
  and slash or dot names as written, so the game treats them as Legacy
  (VSCode).

The meaning of `LuaProject.Hash` is not known; it is not the MD5 of the
object's `LuaScript`. Global has no `LuaProject` field in the saves seen so
far, even after a save from a Project Folder.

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
- `tts call debugger.status` reports a **Debug Adapter Protocol** endpoint on
  `127.0.0.1` (port shown in the reply; one client at a time). The setting
  `local.ide.vs_code_debugging` is probably its switch (not tried). In the
  editor, F9 or a click in
  the gutter sets a breakpoint and Space suspends at the cursor.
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

## Last verified

With the 2.0 public beta 2 (game v20.0.2), CLI 1.1.0, protocol 1,
December 2026.

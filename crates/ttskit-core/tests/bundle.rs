//! Tests for `--include`: inlining `require()` and `<Include>` on pack.

use std::path::{Path, PathBuf};

use serde_json::Value;
use ttskit_core::{Eol, LuaFormat, PackOptions, pack};

fn write(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// A tree with a global script and UI, an object with a script, and a lib
/// directory next to it.
struct Fixture {
    _tmp: tempfile::TempDir,
    tree: PathBuf,
    lib: PathBuf,
}

fn fixture(script: &str, ui: &str) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    let lib = tmp.path().join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    write(
        &tree,
        "save.json",
        r#"{"LuaScript": "file:script.lua", "XmlUI": "file:ui.xml", "ObjectStates": "dir:objects"}"#,
    );
    write(&tree, "script.lua", script);
    write(&tree, "ui.xml", ui);
    write(&tree, "objects/index.json", r#"["A.1", "B.2"]"#);
    for (dir, script) in [("A.1", "local u = require(\"util\")"), ("B.2", "-- none")] {
        write(
            &tree,
            &format!("objects/{dir}/object.json"),
            r#"{"GUID": "x", "LuaScript": "file:script.lua"}"#,
        );
        write(&tree, &format!("objects/{dir}/script.lua"), script);
    }
    Fixture {
        _tmp: tmp,
        tree,
        lib,
    }
}

fn run(f: &Fixture, includes: &[&Path], lua_format: LuaFormat) -> Result<Value, String> {
    let options = PackOptions {
        keep_eol: false,
        native: Eol::Crlf,
        includes: includes.iter().map(|p| p.to_path_buf()).collect(),
        lua_format,
        ..PackOptions::new(false)
    };
    pack(&f.tree, &options)
        .map(|p| serde_json::from_slice(&p.bytes).unwrap())
        .map_err(|e| e.to_string())
}

fn lua(v: &Value) -> &str {
    v["LuaScript"].as_str().unwrap()
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

#[test]
fn without_include_scripts_are_untouched() {
    let f = fixture("local a = require(\"util\")", "<Include src=\"x\"/>");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[], LuaFormat::Default).unwrap();
    assert_eq!(lua(&v), "local a = require(\"util\")");
    assert_eq!(v["XmlUI"], "<Include src=\"x\"/>");
}

#[test]
fn inlines_nested_shared_and_dotted_modules() {
    let f = fixture(
        "local a = require(\"a\")\nlocal b = require 'sub.b'\nlocal c = require(\"sub/b\")\nprint(a, b, c)",
        "",
    );
    write(
        &f.lib,
        "a.lua",
        "local s = require(\"shared\")\nreturn { s = s }",
    );
    write(
        &f.lib,
        "sub/b.lua",
        "local s = require(\"shared\")\nreturn s",
    );
    write(&f.lib, "shared.ttslua", "return 42");
    write(&f.lib, "util.lua", "return 'util'");
    let v = run(&f, &[&f.lib], LuaFormat::Legacy).unwrap();
    let main = lua(&v);
    assert!(main.contains("__bundle_register(\"a\""), "{main}");
    assert!(main.contains("__bundle_register(\"sub.b\""), "{main}");
    // `sub/b` is the same file as `sub.b`: an alias, not a second copy.
    assert!(
        main.contains("__bundle_register(\"sub/b\", function(require, _LOADED, __bundle_register, __bundle_modules)\nreturn require(\"sub.b\")"),
        "{main}"
    );
    // Used by two modules, registered once.
    assert_eq!(count(main, "__bundle_register(\"shared\""), 1, "{main}");
    assert_eq!(count(main, "return 42"), 1);
    assert!(main.contains("__bundle_register(\"__root\""));
    assert!(main.ends_with("return __bundle_require(\"__root\")\n"));
    assert!(!main.contains('\r'));

    // Every object is bundled on its own: A uses `util`, B needs nothing.
    let objects = v["ObjectStates"].as_array().unwrap();
    let a = objects[0]["LuaScript"].as_str().unwrap();
    assert!(a.contains("__bundle_register(\"util\"") && a.contains("return 'util'"));
    assert_eq!(objects[1]["LuaScript"], "-- none");
}

#[test]
fn lua_cycles_are_registered_once() {
    let f = fixture("require(\"a\")", "");
    write(&f.lib, "a.lua", "local b = require(\"b\")\nreturn {}");
    write(&f.lib, "b.lua", "local a = require(\"a\")\nreturn {}");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Legacy).unwrap();
    let main = lua(&v);
    assert_eq!(count(main, "__bundle_register(\"a\""), 1);
    assert_eq!(count(main, "__bundle_register(\"b\""), 1);
}

#[test]
fn only_real_literal_requires_are_followed() {
    let f = fixture(
        "-- require(\"in_comment\")\n--[[ require(\"in_block\") ]]\nlocal s = \"require('in_string')\"\nlocal l = [[ require(\"in_long\") ]]\nlocal d = require(name)\nlocal m = obj.require(\"member\")\nlocal n = obj:require(\"method\")\nlocal r = require(\"real\")\nlocal cat = x..require(\"after_concat\")\n",
        "",
    );
    write(&f.lib, "real.lua", "return 1");
    write(&f.lib, "after_concat.lua", "return 2");
    write(&f.lib, "util.lua", "return 3");
    let v = run(&f, &[&f.lib], LuaFormat::Legacy).unwrap();
    let main = lua(&v);
    assert!(main.contains("__bundle_register(\"real\""));
    assert!(main.contains("__bundle_register(\"after_concat\""));
    for name in [
        "in_comment",
        "in_block",
        "in_string",
        "in_long",
        "member",
        "method",
    ] {
        assert!(
            !main.contains(&format!("__bundle_register(\"{name}\"")),
            "{name}"
        );
    }
}

#[test]
fn already_bundled_script_is_left_alone() {
    let script = "__bundle_register(\"x\", function() end)\nrequire(\"missing\")";
    let f = fixture(script, "");
    write(&f.lib, "util.lua", "return 1");
    assert_eq!(
        lua(&run(&f, &[&f.lib], LuaFormat::Default).unwrap()),
        script
    );
}

#[test]
fn include_directories_are_searched_in_order() {
    let f = fixture("require(\"m\")", "");
    let other = f.lib.parent().unwrap().join("other");
    write(&other, "m.lua", "return 'other'");
    write(&f.lib, "m.lua", "return 'lib'");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&other, &f.lib], LuaFormat::Default).unwrap();
    assert!(lua(&v).contains("return 'other'") && !lua(&v).contains("return 'lib'"));
    let v = run(&f, &[&f.lib, &other], LuaFormat::Default).unwrap();
    assert!(lua(&v).contains("return 'lib'"));
}

#[test]
fn missing_module_names_module_and_requiring_file() {
    let f = fixture("require(\"nope\")", "");
    write(&f.lib, "util.lua", "return 1");
    let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
    assert!(message.contains("\"nope\""), "{message}");
    assert!(message.contains("script.lua"), "{message}");
    assert!(message.contains("nope.lua"), "{message}");

    // Missing from inside a module: that module's file is named.
    let f = fixture("require(\"a\")", "");
    write(&f.lib, "a.lua", "require(\"deep.gone\")");
    write(&f.lib, "util.lua", "return 1");
    let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
    assert!(message.contains("\"deep.gone\""), "{message}");
    assert!(message.contains("a.lua"), "{message}");
}

#[test]
fn module_names_cannot_leave_the_include_directory() {
    for name in ["../secret", "..x", "a..b", "/abs"] {
        let f = fixture(&format!("require(\"{name}\")"), "");
        write(&f.lib, "util.lua", "return 1");
        let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
        assert!(message.contains("not a valid"), "{name}: {message}");
    }
}

#[test]
fn include_dir_must_exist() {
    let f = fixture("", "");
    let message = run(&f, &[&f.lib.join("missing")], LuaFormat::Default).unwrap_err();
    assert!(message.contains("not a directory"), "{message}");
}

#[test]
fn line_endings_follow_the_normal_rules() {
    let f = fixture("require(\"a\")\r\nprint(1)\r\n", "");
    write(&f.lib, "a.lua", "return 1\r\n");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    assert!(!lua(&v).contains('\r'));
}

#[test]
fn xml_includes_are_inlined_recursively() {
    let f = fixture(
        "",
        "<Panel>\n  <Include src=\"widgets/button\"/>\n  <Include src='row' ></Include>\n  <!-- <Include src=\"in_comment\"/> -->\n  <![CDATA[<Include src=\"in_cdata\"/>]]>\n</Panel>",
    );
    write(
        &f.lib,
        "widgets/button.xml",
        "<Button>\r\n<Include src=\"icon\"/></Button>",
    );
    write(&f.lib, "icon.xml", "<Image/>");
    write(&f.lib, "row.xml", "<Row/>");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    assert_eq!(
        v["XmlUI"],
        "<Panel>\n  <Button>\n<Image/></Button>\n  <Row/>\n  <!-- <Include src=\"in_comment\"/> -->\n  <![CDATA[<Include src=\"in_cdata\"/>]]>\n</Panel>"
    );
}

#[test]
fn xml_missing_include_and_cycle_are_errors() {
    let f = fixture("", "<Include src=\"gone\"/>");
    write(&f.lib, "util.lua", "return 1");
    let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
    assert!(
        message.contains("\"gone\"") && message.contains("ui.xml"),
        "{message}"
    );

    let f = fixture("", "<Include src=\"a\"/>");
    write(&f.lib, "util.lua", "return 1");
    write(&f.lib, "a.xml", "<Include src=\"b\"/>");
    write(&f.lib, "b.xml", "<Include src=\"a\"/>");
    let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
    assert!(message.contains("include cycle"), "{message}");
    assert!(
        message.contains("a.xml") && message.contains("b.xml"),
        "{message}"
    );

    let f = fixture("", "<Include/>");
    write(&f.lib, "util.lua", "return 1");
    let message = run(&f, &[&f.lib], LuaFormat::Default).unwrap_err();
    assert!(message.contains("no src attribute"), "{message}");
}

// ------------------------------------------------ Default script format ----

/// The `LuaProject.Hash` of a script, computed independently of ttskit.
fn hash(script: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(script.as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// A tree with only `save.json` and, if given, `script.lua`.
fn bare(save_json: &str, script: Option<&str>) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    let lib = tmp.path().join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    write(&tree, "save.json", save_json);
    if let Some(script) = script {
        write(&tree, "script.lua", script);
    }
    Fixture {
        _tmp: tmp,
        tree,
        lib,
    }
}

/// Packs a bare tree with the modules in `lib`, LF output.
fn run_save(save_json: &str, script: &str, lib: &[(&str, &str)], format: LuaFormat) -> Value {
    let f = bare(save_json, Some(script));
    for (rel, text) in lib {
        write(&f.lib, rel, text);
    }
    run(&f, &[&f.lib], format).unwrap()
}

#[test]
fn default_bundle_starts_with_the_luabundle_header() {
    let f = fixture("require(\"a\")", "");
    write(&f.lib, "a.lua", "return 1");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    let lines: Vec<&str> = lua(&v).lines().collect();
    assert_eq!(lines[0], "-- Bundled by luabundle {\"version\":\"1.6.0\"}");
    assert_eq!(
        lines[1],
        "-- Written by ttskit in the Default script format"
    );
    // Then the prelude body, without its own first comment line.
    assert!(
        lines[2].starts_with("local __bundle_require, __bundle_loaded"),
        "{}",
        lines[2]
    );
    assert_eq!(count(lua(&v), "-- Bundled by"), 1);
    assert!(lua(&v).ends_with("return __bundle_require(\"__root\")\n"));

    // Legacy says so in its second line.
    let v = run(&f, &[&f.lib], LuaFormat::Legacy).unwrap();
    assert!(
        lua(&v).starts_with(
            "-- Bundled by luabundle {\"version\":\"1.6.0\"}\n-- Written by ttskit in the legacy"
        ),
        "{}",
        lua(&v)
    );
}

#[test]
fn default_registers_dotted_names_and_rewrites_requires() {
    let script = "local a = require(\"a/b\")\n\
                  local b = require 'a.b'\n\
                  local c = require[[c/d]]\n\
                  local d = require \"c/d\"\n\
                  local e = require('e')\n\
                  local f = require ( 'sub/e' )\n";
    let f = fixture(script, "");
    write(
        &f.lib,
        "a/b.lua",
        "local d = require('c/d')\nlocal s = require[==[\nsub/e]==]\nreturn d",
    );
    write(&f.lib, "c/d.lua", "return 1");
    write(&f.lib, "e.lua", "return 2");
    write(&f.lib, "sub/e.ttslua", "return 3");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    let main = lua(&v);
    // One module per file, under its dotted name; no alias modules.
    for name in ["a.b", "c.d", "e", "sub.e"] {
        assert_eq!(
            count(main, &format!("__bundle_register(\"{name}\"")),
            1,
            "{name}: {main}"
        );
    }
    assert!(!main.contains("__bundle_register(\"a/b\""), "{main}");
    assert!(!main.contains("__bundle_register(\"c/d\""), "{main}");
    assert!(!main.contains("__bundle_register(\"sub/e\""), "{main}");
    assert_eq!(count(main, "__bundle_register("), 5, "{main}");
    // Only the literal token changes; already dotted names stay as written.
    assert!(
        main.contains(
            "function(require, _LOADED, __bundle_register, __bundle_modules)\n\
             local a = require(\"a.b\")\n\
             local b = require 'a.b'\n\
             local c = require\"c.d\"\n\
             local d = require \"c.d\"\n\
             local e = require('e')\n\
             local f = require ( \"sub.e\" )\n\nend)\n"
        ),
        "{main}"
    );
    // Module bodies are rewritten too.
    assert!(
        main.contains("local d = require(\"c.d\")\nlocal s = require\"sub.e\"\nreturn d"),
        "{main}"
    );
}

#[test]
fn default_leaves_non_literal_requires_untouched() {
    let script = "-- require(\"x/in_comment\")\n\
                  --[[ require(\"x/in_block\") ]]\n\
                  local s = \"require('x/in_string')\"\n\
                  local l = [[ require(\"x/in_long\") ]]\n\
                  local d = require(name)\n\
                  local m = obj.require(\"x/member\")\n\
                  local n = obj:require(\"x/method\")\n\
                  local r = require(\"x/real\")\n";
    let f = fixture(script, "");
    write(&f.lib, "x/real.lua", "return 1");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    let main = lua(&v);
    let expected = script.replace("require(\"x/real\")", "require(\"x.real\")");
    assert!(main.contains(&expected), "{main}");
    assert_eq!(count(main, "__bundle_register("), 2, "{main}");
}

#[test]
fn default_sets_lua_project_with_the_hash_of_the_script() {
    let f = fixture("require(\"a\")", "");
    write(&f.lib, "a.lua", "return 1");
    write(&f.lib, "util.lua", "return 1");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    assert_eq!(
        v["LuaProject"],
        serde_json::json!({"Format": "Default", "Hash": hash(lua(&v))})
    );
    // No LuaScriptState: right after LuaScript.
    assert_eq!(
        keys(&v),
        ["LuaScript", "LuaProject", "XmlUI", "ObjectStates"]
    );
    let objects = v["ObjectStates"].as_array().unwrap();
    assert_eq!(objects[0]["LuaProject"]["Hash"], hash(lua(&objects[0])));
    assert_eq!(keys(&objects[0]), ["GUID", "LuaScript", "LuaProject"]);
    // Not bundled: no LuaProject.
    assert!(objects[1].get("LuaProject").is_none());
    assert_eq!(hash(lua(&objects[0])).len(), 32);
}

#[test]
fn new_lua_project_goes_after_lua_script_state() {
    let v = run_save(
        r#"{"LuaScript": "file:script.lua", "Name": "x", "LuaScriptState": "s", "XmlUI": ""}"#,
        "require(\"a\")",
        &[("a.lua", "return 1")],
        LuaFormat::Default,
    );
    assert_eq!(
        keys(&v),
        ["LuaScript", "Name", "LuaScriptState", "LuaProject", "XmlUI"]
    );
    assert_eq!(v["LuaProject"]["Hash"], hash(lua(&v)));
}

#[test]
fn bundling_replaces_an_existing_lua_project_in_place() {
    let save = r#"{"LuaProject": {"Format": "Legacy", "Hash": "x", "Files": {"a": "b"}}, "LuaScript": "file:script.lua"}"#;
    let v = run_save(
        save,
        "require(\"a\")",
        &[("a.lua", "return 1")],
        LuaFormat::Default,
    );
    assert_eq!(keys(&v), ["LuaProject", "LuaScript"]);
    assert_eq!(
        v["LuaProject"],
        serde_json::json!({"Format": "Default", "Hash": hash(lua(&v))})
    );

    // Legacy removes it.
    let v = run_save(
        r#"{"LuaScript": "file:script.lua", "LuaProject": {"Format": "Default", "Hash": "x"}}"#,
        "require(\"a\")",
        &[("a.lua", "return 1")],
        LuaFormat::Legacy,
    );
    assert!(v.get("LuaProject").is_none(), "{v}");
    assert!(lua(&v).contains("__bundle_register(\"a\""));
}

#[test]
fn hash_covers_crlf_line_endings() {
    let f = fixture("require(\"a\")\nprint(1)\n", "");
    write(&f.lib, "a.lua", "return 1\n");
    write(&f.lib, "util.lua", "return 1");
    let options = PackOptions {
        native: Eol::Crlf,
        includes: vec![f.lib.clone()],
        lua_format: LuaFormat::Default,
        ..PackOptions::new(true)
    };
    let v: Value = serde_json::from_slice(&pack(&f.tree, &options).unwrap().bytes).unwrap();
    let main = lua(&v);
    assert!(main.starts_with("-- Bundled by luabundle {\"version\":\"1.6.0\"}\r\n"));
    assert!(!main.replace("\r\n", "").contains('\n'), "{main}");
    assert_eq!(v["LuaProject"]["Hash"], hash(main));
    assert_ne!(hash(main), hash(&main.replace("\r\n", "\n")));
}

#[test]
fn stale_default_hash_is_refreshed_without_bundling() {
    // Inline script, Hash missing: added after Format; Files and other keys
    // stay where they are.
    let f = bare(
        r#"{"LuaScript": "print(1)", "LuaProject": {"Files": {"a": "b"}, "Format": "Default", "Extra": 1}, "XmlUI": ""}"#,
        None,
    );
    let v = run(&f, &[], LuaFormat::Legacy).unwrap();
    assert_eq!(keys(&v), ["LuaScript", "LuaProject", "XmlUI"]);
    assert_eq!(keys(&v["LuaProject"]), ["Files", "Format", "Hash", "Extra"]);
    assert_eq!(v["LuaProject"]["Hash"], hash("print(1)"));
    assert_eq!(v["LuaProject"]["Files"], serde_json::json!({"a": "b"}));

    // Script from a file, stale Hash: replaced in place.
    let f = bare(
        r#"{"LuaScript": "file:script.lua", "LuaProject": {"Hash": "00", "Format": "Default", "Files": {}}}"#,
        Some("print(2)\n"),
    );
    let v = run(&f, &[], LuaFormat::Default).unwrap();
    assert_eq!(keys(&v["LuaProject"]), ["Hash", "Format", "Files"]);
    assert_eq!(v["LuaProject"]["Hash"], hash("print(2)\n"));

    // An already bundled script is not bundled again, but its hash is fixed.
    let script = "-- Bundled by luabundle\n__bundle_register(\"x\", function() end)\n";
    let f = bare(
        r#"{"LuaScript": "file:script.lua", "LuaProject": {"Format": "Default", "Hash": "00"}}"#,
        Some(script),
    );
    let v = run(&f, &[&f.lib], LuaFormat::Legacy).unwrap();
    assert_eq!(lua(&v), script);
    assert_eq!(v["LuaProject"]["Hash"], hash(script));
}

#[test]
fn lua_project_is_left_alone_unless_default_with_a_script() {
    for save in [
        r#"{"LuaScript": "", "LuaProject": {"Format": "Default", "Hash": "00"}}"#,
        r#"{"LuaProject": {"Format": "Default", "Hash": "00"}}"#,
        r#"{"LuaScript": "print(1)", "LuaProject": {"Format": "Other", "Hash": "00"}}"#,
        r#"{"LuaScript": "print(1)", "LuaProject": "Default"}"#,
    ] {
        let f = bare(save, None);
        let v = run(&f, &[], LuaFormat::Default).unwrap();
        let expected: Value = serde_json::from_str(save).unwrap();
        assert_eq!(v["LuaProject"], expected["LuaProject"], "{save}");
    }

    // A correct hash stays as it is.
    let save = format!(
        r#"{{"LuaScript": "print(1)", "LuaProject": {{"Format": "Default", "Hash": "{}"}}}}"#,
        hash("print(1)")
    );
    let f = bare(&save, None);
    let v = run(&f, &[], LuaFormat::Default).unwrap();
    assert_eq!(v, serde_json::from_str::<Value>(&save).unwrap());
}

// ------------------------------------------------ Per-object modules/ ----

/// Packs `f` and returns the save and the warnings.
fn run_warn(f: &Fixture, includes: &[&Path], lua_format: LuaFormat) -> (Value, Vec<String>) {
    let options = PackOptions {
        includes: includes.iter().map(|p| p.to_path_buf()).collect(),
        lua_format,
        ..PackOptions::new(false)
    };
    let packed = pack(&f.tree, &options).unwrap();
    (
        serde_json::from_slice(&packed.bytes).unwrap(),
        packed.warnings,
    )
}

#[test]
fn modules_dir_bundles_without_include_for_global_and_nested_objects() {
    let f = bare(
        r#"{"LuaScript": "file:script.lua", "ObjectStates": "dir:objects"}"#,
        Some("local c = require(\"lib/colors\")"),
    );
    write(&f.tree, "modules/lib/colors.lua", "return 'red'");
    write(&f.tree, "objects/index.json", r#"["Bag.1"]"#);
    write(
        &f.tree,
        "objects/Bag.1/object.json",
        r#"{"GUID": "1", "ContainedObjects": "dir:contents"}"#,
    );
    write(
        &f.tree,
        "objects/Bag.1/contents/index.json",
        r#"["Leaf.2"]"#,
    );
    let leaf = "objects/Bag.1/contents/Leaf.2/";
    write(
        &f.tree,
        &format!("{leaf}object.json"),
        r#"{"GUID": "2", "LuaScript": "file:script.lua"}"#,
    );
    write(&f.tree, &format!("{leaf}script.lua"), "require('m')");
    write(&f.tree, &format!("{leaf}modules/m.lua"), "return 'leaf'");

    let (v, warnings) = run_warn(&f, &[], LuaFormat::Default);
    assert!(warnings.is_empty(), "{warnings:?}");
    let main = lua(&v);
    assert!(main.starts_with("-- Bundled by luabundle"), "{main}");
    assert!(main.contains("__bundle_register(\"lib.colors\""), "{main}");
    assert!(main.contains("local c = require(\"lib.colors\")"), "{main}");
    assert_eq!(
        v["LuaProject"],
        serde_json::json!({"Format": "Default", "Hash": hash(main)})
    );
    let leaf = &v["ObjectStates"][0]["ContainedObjects"][0];
    assert!(lua(leaf).contains("__bundle_register(\"m\""), "{leaf}");
    assert!(lua(leaf).contains("return 'leaf'"));
    // The global modules are not visible to the object.
    assert!(!lua(leaf).contains("lib.colors"));
    assert_eq!(leaf["LuaProject"]["Hash"], hash(lua(leaf)));
}

#[test]
fn modules_dir_is_searched_before_include_dirs() {
    let f = bare(
        r#"{"LuaScript": "file:script.lua"}"#,
        Some("require(\"m\")\nrequire(\"shared\")"),
    );
    write(&f.tree, "modules/m.lua", "return 'local'");
    write(&f.lib, "m.lua", "return 'lib'");
    write(&f.lib, "shared.lua", "return 'shared'");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    let main = lua(&v);
    assert!(main.contains("return 'local'") && !main.contains("return 'lib'"));
    assert!(main.contains("return 'shared'"), "{main}");
}

#[test]
fn unreached_modules_are_registered_and_listed_in_files() {
    let f = bare(
        r#"{"LuaScript": "file:script.lua", "XmlUI": ""}"#,
        Some("require(\"a\")"),
    );
    write(&f.tree, "modules/a.lua", "return 'a'");
    write(
        &f.tree,
        "modules/lib/manifest.lua",
        "local a = require(\"a\")\r\nlocal s = require(\"sub/shared\")\r\nreturn a\r\n",
    );
    write(
        &f.tree,
        "modules/b.ttslua",
        "local x = require('lib/manifest')",
    );
    write(&f.lib, "sub/shared.lua", "return 'shared'");
    let v = run(&f, &[&f.lib], LuaFormat::Default).unwrap();
    let main = lua(&v);
    // Reached first, then the unreached ones in path order, with their own
    // requires followed.
    let order: Vec<usize> = [
        "\"a\"",
        "\"b\"",
        "\"lib.manifest\"",
        "\"sub.shared\"",
        "\"__root\"",
    ]
    .iter()
    .map(|n| main.find(&format!("__bundle_register({n}")).expect(n))
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{main}");
    assert_eq!(count(main, "__bundle_register("), 5, "{main}");
    // Bodies are rewritten.
    assert!(
        main.contains("local x = require(\"lib.manifest\")"),
        "{main}"
    );
    assert!(main.contains("local s = require(\"sub.shared\")"), "{main}");
    // `b` requires `lib/manifest`, but no require of the script reaches
    // either: both are listed, with the source text as written (LF).
    let project = &v["LuaProject"];
    assert_eq!(keys(project), ["Format", "Hash", "Files"]);
    assert_eq!(project["Hash"], hash(main));
    assert_eq!(
        project["Files"],
        serde_json::json!({
            "b": "local x = require('lib/manifest')",
            "lib/manifest": "local a = require(\"a\")\nlocal s = require(\"sub/shared\")\nreturn a\n",
        })
    );
    assert_eq!(keys(&project["Files"]), ["b", "lib/manifest"]);
}

#[test]
fn no_files_when_every_module_is_reached() {
    let f = bare(
        r#"{"LuaScript": "file:script.lua"}"#,
        Some("require(\"a\")\nrequire(\"lib.b\")"),
    );
    write(&f.tree, "modules/a.lua", "return 1");
    write(&f.tree, "modules/lib/b.lua", "return 2");
    let v = run(&f, &[], LuaFormat::Default).unwrap();
    assert_eq!(
        v["LuaProject"],
        serde_json::json!({"Format": "Default", "Hash": hash(lua(&v))})
    );
}

#[test]
fn legacy_registers_unreached_modules_under_slash_names() {
    let f = bare(
        r#"{"LuaScript": "file:script.lua", "LuaProject": {"Format": "Default"}}"#,
        Some("print(1)"),
    );
    write(
        &f.tree,
        "modules/lib/manifest.lua",
        "return require(\"lib/x\")",
    );
    write(&f.tree, "modules/lib/x.lua", "return 1");
    let v = run(&f, &[], LuaFormat::Legacy).unwrap();
    let main = lua(&v);
    assert!(
        main.starts_with(
            "-- Bundled by luabundle {\"version\":\"1.6.0\"}\n-- Written by ttskit in the legacy"
        ),
        "{main}"
    );
    assert!(
        main.contains("__bundle_register(\"lib/manifest\""),
        "{main}"
    );
    assert!(main.contains("return require(\"lib/x\")"), "{main}");
    assert_eq!(count(main, "__bundle_register(\"lib/x\""), 1, "{main}");
    assert!(!main.contains("lib.manifest"), "{main}");
    assert!(v.get("LuaProject").is_none(), "{v}");
}

#[test]
fn dotted_path_segments_are_an_error_in_default_only() {
    for rel in ["my.lib/x.lua", "a.b.lua"] {
        let f = bare(r#"{"LuaScript": "file:script.lua"}"#, Some("print(1)"));
        write(&f.tree, &format!("modules/{rel}"), "return 1");
        let message = run(&f, &[], LuaFormat::Default).unwrap_err();
        let file = Path::new(rel).file_name().unwrap().to_str().unwrap();
        assert!(message.contains(file), "{rel}: {message}");
        assert!(message.contains("modules"), "{rel}: {message}");

        let v = run(&f, &[], LuaFormat::Legacy).unwrap();
        let name = rel.trim_end_matches(".lua");
        assert!(
            lua(&v).contains(&format!("__bundle_register(\"{name}\"")),
            "{rel}: {}",
            lua(&v)
        );
    }
}

#[test]
fn lua_wins_over_ttslua_in_modules_dir() {
    for script in ["print(1)", "require(\"x\")"] {
        let f = bare(r#"{"LuaScript": "file:script.lua"}"#, Some(script));
        write(&f.tree, "modules/x.lua", "return 'lua'");
        write(&f.tree, "modules/x.ttslua", "return 'ttslua'");
        let v = run(&f, &[], LuaFormat::Default).unwrap();
        let main = lua(&v);
        assert_eq!(count(main, "__bundle_register(\"x\""), 1, "{main}");
        assert!(main.contains("return 'lua'") && !main.contains("return 'ttslua'"));
    }
}

#[test]
fn modules_dir_without_a_script_file_is_ignored_with_a_warning() {
    for save in [
        r#"{"LuaScript": "print(1)"}"#,
        r#"{"LuaScript": ""}"#,
        r#"{"Name": "x"}"#,
    ] {
        let f = bare(save, None);
        write(&f.tree, "modules/a.lua", "return 1");
        let (v, warnings) = run_warn(&f, &[], LuaFormat::Default);
        assert_eq!(v, serde_json::from_str::<Value>(save).unwrap(), "{save}");
        assert_eq!(warnings.len(), 1, "{save}: {warnings:?}");
        assert!(warnings[0].contains("modules"), "{warnings:?}");
    }

    // An object's modules/ next to an inline script.
    let f = bare(r#"{"ObjectStates": "dir:objects"}"#, None);
    write(&f.tree, "objects/index.json", r#"["A.1"]"#);
    write(
        &f.tree,
        "objects/A.1/object.json",
        r#"{"LuaScript": "require(\"a\")"}"#,
    );
    write(&f.tree, "objects/A.1/modules/a.lua", "return 1");
    let (v, warnings) = run_warn(&f, &[], LuaFormat::Default);
    assert_eq!(v["ObjectStates"][0]["LuaScript"], "require(\"a\")");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("objects/A.1/modules"), "{warnings:?}");
}

#[test]
fn already_bundled_script_ignores_modules_dir_with_a_warning() {
    let script = "__bundle_register(\"x\", function() end)\nrequire(\"a\")";
    let f = bare(r#"{"LuaScript": "file:script.lua"}"#, Some(script));
    write(&f.tree, "modules/a.lua", "return 1");
    let (v, warnings) = run_warn(&f, &[], LuaFormat::Default);
    assert_eq!(lua(&v), script);
    assert!(v.get("LuaProject").is_none());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("modules") && warnings[0].contains("already bundled"),
        "{warnings:?}"
    );
}

#[test]
fn modules_dir_without_lua_files_changes_nothing() {
    let f = bare(r#"{"LuaScript": "file:script.lua"}"#, Some("print(1)\r\n"));
    std::fs::create_dir_all(f.tree.join("modules/empty")).unwrap();
    write(&f.tree, "modules/readme.txt", "not lua");
    let (v, warnings) = run_warn(&f, &[], LuaFormat::Default);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(v, serde_json::json!({"LuaScript": "print(1)\n"}));
}

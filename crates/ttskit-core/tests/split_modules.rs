//! Tests for `save unpack --split-modules`: splitting bundled scripts into
//! `script.lua` and `modules/`.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use ttskit_core::{
    AssetMap, Eol, LuaFormat, PackOptions, UnpackOptions, Unpacked, pack, unpack, unpack_with,
};

const REG: &str = "function(require, _LOADED, __bundle_register, __bundle_modules)";

/// A prelude in the style of the game's Default bundles.
const GAME_PRELUDE: &str = "-- Bundled by luabundle {\"version\":\"1.6.0\"}\n\
local __bundle_require, __bundle_loaded, __bundle_register, __bundle_modules = (function(superRequire)\n\
\tlocal loadingPlaceholder = {[{}] = true}\n\
\tlocal register\n\
\tlocal modules = {}\n\
\treturn require, loaded, register, modules\n\
end)(nil)\n";

/// A bundle of `prelude` and the `(name, body)` modules, as the bundlers
/// write it.
fn bundle(prelude: &str, modules: &[(&str, &str)]) -> String {
    let mut out = prelude.to_owned();
    for (name, body) in modules {
        out.push_str(&format!(
            "__bundle_register(\"{name}\", {REG}\n{body}\nend)\n"
        ));
    }
    out.push_str("return __bundle_require(\"__root\")\n");
    out
}

const ROOT: &str = "local hex = require(\"lib.colors.hex\")\nfunction onLoad()\n  print(hex)\nend";
const HEX: &str = "local M = {}\nM.red = \"ff0000\"\nreturn M";
const MANIFEST: &str = "return { name = \"lib\" }";

fn game_bundle() -> String {
    bundle(
        GAME_PRELUDE,
        &[
            ("__root", ROOT),
            ("lib.colors.hex", HEX),
            ("lib.manifest", MANIFEST),
        ],
    )
}

fn game_save() -> Value {
    json!({
        "SaveName": "x",
        "LuaScript": game_bundle(),
        "LuaProject": {
            "Format": "Default",
            "Hash": "00",
            "Files": {"lib/manifest": MANIFEST, "lib/extra": "return 'extra'"},
            "Other": 1
        },
        "XmlUI": "",
    })
}

fn split(save: &Value, eol: Eol) -> Unpacked {
    unpack_with(
        &serde_json::to_vec(save).unwrap(),
        eol,
        &AssetMap::new(),
        UnpackOptions {
            split_modules: true,
        },
    )
    .unwrap()
}

fn files(u: &Unpacked) -> BTreeMap<String, String> {
    u.files
        .iter()
        .map(|f| (f.path.clone(), String::from_utf8(f.data.clone()).unwrap()))
        .collect()
}

fn json_of(u: &Unpacked, path: &str) -> Value {
    serde_json::from_str(&files(u)[path]).unwrap()
}

fn hash(script: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(script.as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn splits_a_game_default_bundle_with_files() {
    let u = split(&game_save(), Eol::Lf);
    let f = files(&u);
    assert_eq!(f["script.lua"], ROOT);
    assert_eq!(f["modules/lib/colors/hex.lua"], HEX);
    assert_eq!(f["modules/lib/manifest.lua"], MANIFEST);
    assert_eq!(f["modules/lib/extra.lua"], "return 'extra'");
    assert_eq!(
        f.keys().filter(|p| p.starts_with("modules/")).count(),
        3,
        "{f:?}"
    );
    let save = json_of(&u, "save.json");
    assert_eq!(save["LuaScript"], "file:script.lua");
    assert_eq!(
        save["LuaProject"],
        json!({"Format": "Default", "Hash": "00", "Other": 1})
    );
    assert!(u.report.split_skipped.is_empty());
    // Module files are tracked like any other file (for --clean).
    let meta = json_of(&u, ".ttskit/unpack.json");
    let listed: Vec<&str> = meta["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(listed.contains(&"modules/lib/colors/hex.lua"), "{listed:?}");
    assert!(listed.contains(&"modules/lib/extra.lua"), "{listed:?}");
}

#[test]
fn legacy_aliases_are_dropped() {
    let text = bundle(
        "-- Bundled by ttskit (module registry compatible with the Tabletop Simulator editor plugins)\nlocal x = 1\n",
        &[
            ("sub.b", "return 'b'"),
            ("sub/b", "return require(\"sub.b\")"),
            ("other", "return require(\"sub.b\")"),
            ("__root", "require(\"sub/b\")"),
        ],
    );
    let u = split(&json!({"LuaScript": text}), Eol::Lf);
    let f = files(&u);
    assert_eq!(f["modules/sub/b.lua"], "return 'b'");
    // Not an alias of the same path: kept.
    assert_eq!(f["modules/other.lua"], "return require(\"sub.b\")");
    assert_eq!(f["script.lua"], "require(\"sub/b\")");
    assert!(u.report.split_skipped.is_empty());
    assert!(json_of(&u, "save.json").get("LuaProject").is_none());
}

#[test]
fn crlf_bundles_are_split_and_keep_their_recorded_style() {
    let mut save = game_save();
    save["LuaScript"] = json!(game_bundle().replace('\n', "\r\n"));
    let u = split(&save, Eol::Lf);
    let f = files(&u);
    assert_eq!(f["script.lua"], ROOT);
    assert_eq!(f["modules/lib/colors/hex.lua"], HEX);
    let meta = json_of(&u, ".ttskit/unpack.json");
    assert_eq!(meta["eol"]["script.lua"], "crlf");
    assert_eq!(meta["eol"]["modules/lib/colors/hex.lua"], "crlf");

    let u = split(&save, Eol::Crlf);
    assert_eq!(
        files(&u)["modules/lib/colors/hex.lua"],
        HEX.replace('\n', "\r\n")
    );
}

#[test]
fn objects_at_any_depth_are_split() {
    let script = bundle("", &[("__root", "require('m')"), ("m", "return 'm'")]);
    let save = json!({
        "ObjectStates": [{
            "Name": "Bag",
            "GUID": "bag001",
            "ContainedObjects": [{"Name": "Block", "GUID": "in0001", "LuaScript": script}],
            "States": {"2": {"Name": "Block", "GUID": "st0001", "LuaScript": script}},
        }],
    });
    let u = split(&save, Eol::Lf);
    let f = files(&u);
    let modules: Vec<&String> = f.keys().filter(|p| p.ends_with("/modules/m.lua")).collect();
    assert_eq!(modules.len(), 2, "{f:?}");
    assert!(
        modules.iter().any(|p| p.contains("/contents/")),
        "{modules:?}"
    );
    assert!(
        modules.iter().any(|p| p.contains("/states/")),
        "{modules:?}"
    );
    for path in modules {
        assert_eq!(f[path], "return 'm'");
        let script = path.replace("modules/m.lua", "script.lua");
        assert_eq!(f[&script], "require('m')");
    }
}

#[test]
fn unsplittable_bundles_stay_whole_with_a_warning() {
    let cases: Vec<(&str, String)> = vec![
        (
            "no return line",
            game_bundle().replace("return __bundle_require(\"__root\")\n", ""),
        ),
        (
            "no __root",
            game_bundle().replace("\"__root\", function", "\"main\", function"),
        ),
        (
            "invalid name",
            bundle("", &[("__root", "x"), ("../up", "return 1")]),
        ),
        (
            "same path twice",
            bundle(
                "",
                &[("__root", "x"), ("a.b", "return 1"), ("a/b", "return 2")],
            ),
        ),
        (
            "registered twice",
            bundle("", &[("__root", "x"), ("a", "return 1"), ("a", "return 1")]),
        ),
        (
            "not a register line",
            "__bundle_register(name, function()\nend)\nreturn __bundle_require(\"__root\")"
                .to_owned(),
        ),
    ];
    for (what, text) in cases {
        let mut save = game_save();
        save["LuaScript"] = json!(text);
        let u = split(&save, Eol::Lf);
        let f = files(&u);
        assert_eq!(f["script.lua"], text, "{what}");
        assert!(!f.keys().any(|p| p.starts_with("modules/")), "{what}");
        assert_eq!(
            json_of(&u, "save.json")["LuaProject"],
            game_save()["LuaProject"],
            "{what}"
        );
        assert_eq!(u.report.split_skipped.len(), 1, "{what}");
        assert_eq!(u.report.split_skipped[0].path, "script.lua", "{what}");
        assert!(!u.report.split_skipped[0].reason.is_empty());
    }

    // A non-string Files entry.
    let mut save = game_save();
    save["LuaProject"]["Files"]["bad"] = json!(1);
    let u = split(&save, Eol::Lf);
    assert_eq!(files(&u)["script.lua"], game_bundle());
    assert!(u.report.split_skipped[0].reason.contains("bad"));
}

#[test]
fn plain_scripts_and_unflagged_unpack_are_unchanged() {
    let bytes = serde_json::to_vec(&game_save()).unwrap();
    let plain = unpack(&bytes, Eol::Lf).unwrap();
    let default = unpack_with(&bytes, Eol::Lf, &AssetMap::new(), UnpackOptions::default()).unwrap();
    assert_eq!(plain, default);
    assert_eq!(files(&plain)["script.lua"], game_bundle());
    assert!(!files(&plain).keys().any(|p| p.starts_with("modules/")));

    // Not a bundle: --split-modules changes nothing.
    let save = json!({"LuaScript": "print(1)", "ObjectStates": [{"GUID": "a", "LuaScript": "x"}]});
    let bytes = serde_json::to_vec(&save).unwrap();
    assert_eq!(unpack(&bytes, Eol::Lf).unwrap(), split(&save, Eol::Lf));
}

#[test]
fn split_tree_packs_back_into_a_default_bundle() {
    let u = split(&game_save(), Eol::Lf);
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    u.write_to_dir(&tree).unwrap();
    let options = PackOptions {
        lua_format: LuaFormat::Default,
        ..PackOptions::new(false)
    };
    let packed = pack(&tree, &options).unwrap();
    assert!(packed.warnings.is_empty(), "{:?}", packed.warnings);
    let v: Value = serde_json::from_slice(&packed.bytes).unwrap();
    let script = v["LuaScript"].as_str().unwrap();
    assert!(script.starts_with("-- Bundled by luabundle"), "{script}");
    for (name, body) in [
        ("__root", ROOT),
        ("lib.colors.hex", HEX),
        ("lib.manifest", MANIFEST),
        ("lib.extra", "return 'extra'"),
    ] {
        assert!(
            script.contains(&format!(
                "__bundle_register(\"{name}\", {REG}\n{body}\nend)\n"
            )),
            "{name}: {script}"
        );
    }
    assert!(script.ends_with("return __bundle_require(\"__root\")\n"));
    assert_eq!(v["LuaProject"]["Hash"], hash(script));
    assert_eq!(v["LuaProject"]["Format"], "Default");
    assert_eq!(
        v["LuaProject"]["Other"],
        json!(null),
        "pack replaces LuaProject"
    );
    assert_eq!(
        v["LuaProject"]["Files"],
        json!({"lib/manifest": MANIFEST, "lib/extra": "return 'extra'"})
    );

    // Unpacking the packed save with --split-modules gives the same modules.
    let again = split(&v, Eol::Lf);
    for path in [
        "script.lua",
        "modules/lib/colors/hex.lua",
        "modules/lib/manifest.lua",
        "modules/lib/extra.lua",
    ] {
        assert_eq!(files(&again)[path], files(&u)[path], "{path}");
    }
}

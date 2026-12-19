use std::process::Command;

fn ttskit(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ttskit"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn help_mentions_cloud() {
    let output = ttskit(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("cloud"));
}

#[test]
fn no_arguments_shows_help_and_fails() {
    let output = ttskit(&[]);
    assert_ne!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage"));
}

#[test]
fn cloud_list_help_mentions_folder() {
    let output = ttskit(&["cloud", "list", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("--folder"));
}

#[cfg(not(feature = "steam"))]
#[test]
fn cloud_list_without_steam_feature_fails() {
    let output = ttskit(&["cloud", "list"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--features steam"));
}

fn ttskit_in(args: &[&str], env_dir: Option<&std::path::Path>) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ttskit"));
    cmd.args(args).env_remove("TTSKIT_BACKUP_DIR");
    if let Some(dir) = env_dir {
        cmd.env("TTSKIT_BACKUP_DIR", dir);
    }
    cmd.output().unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn backup_dir_with_one_backup() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let backup = dir.path().join("20260101T000000Z");
    std::fs::create_dir(&backup).unwrap();
    std::fs::write(backup.join("CloudInfo.bson"), b"abc").unwrap();
    dir
}

#[test]
fn cloud_restore_help_mentions_yes_and_backup_dir() {
    let output = ttskit(&["cloud", "restore", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(text.contains("--yes"));
    assert!(text.contains("--backup-dir"));
}

#[test]
fn cloud_restore_without_backups_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(&["cloud", "restore", "--backup-dir", path], None);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("No backups in"));
}

#[test]
fn cloud_restore_lists_backups() {
    let dir = backup_dir_with_one_backup();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(&["cloud", "restore", "--backup-dir", path], None);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(text.contains("Backups in"));
    assert!(text.contains("20260101T000000Z  CloudInfo.bson 3 bytes, CloudFolder.bson absent"));
}

#[test]
fn cloud_restore_honours_the_backup_dir_env_var() {
    let dir = backup_dir_with_one_backup();
    let output = ttskit_in(&["cloud", "restore"], Some(dir.path()));
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("20260101T000000Z"));
}

#[test]
fn cloud_restore_rejects_an_invalid_name_before_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(&["cloud", "restore", "nope", "--backup-dir", path], None);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("invalid backup name"), "{text}");
    assert!(!text.contains("--features steam"));
}

#[cfg(not(feature = "steam"))]
#[test]
fn cloud_restore_of_an_existing_backup_needs_steam() {
    let dir = backup_dir_with_one_backup();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(
        &["cloud", "restore", "20260101T000000Z", "--backup-dir", path],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("--features steam"));
}

const CONFIG: &str = "[cloud]\nfolder = \"Game\"\n\n[local]\ndir = \"src\"\n";
const SHA1: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

/// A project directory with a config and a hand-written manifest.
fn project() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ttskit.toml"), CONFIG).unwrap();
    let manifest = format!(
        "{{\n  \"version\": 1,\n  \"entries\": [\n    {{\n      \"path\": \"a.png\",\n      \"cloud_path\": \"Game/a.png\",\n      \"sha1\": \"{SHA1}\",\n      \"size\": 3,\n      \"url\": \"https://example.invalid/ugc/1/{SHA1}/\"\n    }}\n  ]\n}}\n"
    );
    std::fs::write(dir.path().join("ttskit.manifest.json"), &manifest).unwrap();
    let config = dir.path().join("ttskit.toml").to_str().unwrap().to_owned();
    (dir, config)
}

#[test]
fn cloud_manifest_prints_the_file_without_steam() {
    let (dir, config) = project();
    let output = ttskit(&["cloud", "manifest", "--config", &config]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let file = std::fs::read_to_string(dir.path().join("ttskit.manifest.json")).unwrap();
    assert_eq!(stdout(&output), file);
    assert_eq!(stderr(&output), "");

    let output = ttskit(&["cloud", "manifest", "--json", "--config", &config]);
    assert_eq!(stdout(&output), file);
}

#[test]
fn cloud_manifest_tsv() {
    let (_dir, config) = project();
    let output = ttskit(&["cloud", "manifest", "--tsv", "--config", &config]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        format!("a.png\thttps://example.invalid/ugc/1/{SHA1}/\n")
    );
}

#[test]
fn cloud_manifest_without_a_manifest_file_is_empty() {
    let (dir, config) = project();
    std::fs::remove_file(dir.path().join("ttskit.manifest.json")).unwrap();
    let output = ttskit(&["cloud", "manifest", "--tsv", "--config", &config]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
    let output = ttskit(&["cloud", "manifest", "--config", &config]);
    assert!(stdout(&output).contains("\"entries\": []"));
}

#[test]
fn cloud_manifest_rejects_tsv_with_json() {
    let (_dir, config) = project();
    let output = ttskit(&["cloud", "manifest", "--tsv", "--json", "--config", &config]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("cannot be used with"));
}

#[test]
fn cloud_manifest_with_a_missing_config_fails() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("ttskit.toml");
    let output = ttskit(&["cloud", "manifest", "--config", config.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("error: "));
    assert_eq!(stdout(&output), "");
}

#[test]
fn cloud_import_tsv_help_mentions_the_flags() {
    let output = ttskit(&["cloud", "import-tsv", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    for flag in ["--config", "--dry-run", "--yes", "--json"] {
        assert!(text.contains(flag), "{flag}");
    }
}

#[test]
fn cloud_import_tsv_checks_local_input_before_connecting() {
    let (dir, config) = project();
    let missing = dir.path().join("nope.tsv");
    let output = ttskit(&[
        "cloud",
        "import-tsv",
        missing.to_str().unwrap(),
        "--config",
        &config,
    ]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("cannot read"), "{text}");
    assert!(!text.contains("--features steam"));
}

fn fixture_path() -> String {
    format!(
        "{}/../../tests/fixtures/custom_assets.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn cloud_scan_prints_json_without_steam() {
    let output = ttskit(&["cloud", "scan", &fixture_path(), "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert!(value["total"].as_u64().unwrap() > 0);
    for host in ["imgur", "steamusercontent", "other"] {
        assert!(value["hosts"][host].is_array(), "{host}");
    }
    assert_eq!(
        value["hosts"]["imgur"][0]["url"],
        "https://i.imgur.com/AAAAAAA.png"
    );
}

#[test]
fn cloud_scan_prints_text() {
    let output = ttskit(&["cloud", "scan", &fixture_path()]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("imgur ("));
}

#[test]
fn cloud_scan_fails_on_missing_or_invalid_files() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("none.json");
    let output = ttskit(&["cloud", "scan", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("error: "));

    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "{").unwrap();
    let output = ttskit(&["cloud", "scan", bad.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.starts_with("error: "), "{text}");
    assert!(text.contains("not a valid save"), "{text}");
}

#[test]
fn cloud_manifest_rejects_an_invalid_ignore_pattern() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("ttskit.toml");
    std::fs::write(&config, format!("{CONFIG}ignore = [\"{{a\"]\n")).unwrap();
    let output = ttskit(&["cloud", "manifest", "--config", config.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).starts_with("error: "));
    assert_eq!(stdout(&output), "");
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn save_unpack_writes_the_tree_and_prints_a_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("MySave");
    let save = fixture("layout_edge_cases.json");
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("Unpacked 23 objects into "), "{text}");
    assert!(first.contains(&out.display().to_string()), "{text}");
    // Warnings go to stderr, so stdout holds only the result.
    assert!(!text.contains("warning"), "{text}");
    let warnings = stderr(&output);
    assert_eq!(
        warnings
            .lines()
            .filter(|l| l.starts_with("warning: "))
            .count(),
        2,
        "{warnings}"
    );
    assert!(warnings.contains("objects/Mixed script.mix001/script.lua"));
    assert!(out.join("save.json").is_file());
    assert!(out.join(".ttskit").join("unpack.json").is_file());
    assert!(
        out.join("objects")
            .join("Board.f00d01")
            .join("script.lua")
            .is_file()
    );
}

#[test]
fn save_unpack_json_has_the_documented_shape() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("MySave");
    let save = fixture("layout_edge_cases.json");
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "output",
            "objects",
            "files",
            "mixed_eol",
            "assets_mapped",
            "split_skipped",
            "dry_run",
            "create",
            "change",
            "remove",
            "unchanged"
        ]
    );
    assert_eq!(value["output"], out.display().to_string());
    assert_eq!(value["objects"], 23);
    assert_eq!(
        value["mixed_eol"],
        serde_json::json!([
            "objects/Mixed script.mix001/script.lua",
            "objects/Tie script.tie001/script.lua"
        ])
    );
    let written = walk_count(&out);
    assert_eq!(value["files"], written);
}

fn walk_count(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            let path = e.path();
            if path.is_dir() { walk_count(&path) } else { 1 }
        })
        .sum()
}

#[test]
fn save_unpack_refuses_a_non_empty_output_dir() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("keep.txt"), "mine").unwrap();
    let save = fixture("containers.json");
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "-o",
        tmp.path().to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not empty"), "{}", stderr(&output));
    assert!(stdout(&output).is_empty());
    let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().collect();
    assert_eq!(names.len(), 1);
}

#[test]
fn save_unpack_reports_unreadable_and_invalid_saves() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let missing = tmp.path().join("missing.json");
    let output = ttskit(&[
        "save",
        "unpack",
        missing.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("cannot read"));

    let bad = tmp.path().join("bad.json");
    std::fs::write(&bad, "[1]").unwrap();
    let output = ttskit(&[
        "save",
        "unpack",
        bad.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("JSON object"),
        "{}",
        stderr(&output)
    );
    assert!(!out.exists());
}

#[test]
fn save_unpack_requires_output() {
    let save = fixture("containers.json");
    let output = ttskit(&["save", "unpack", save.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--output"), "{}", stderr(&output));
}

#[test]
fn save_pack_round_trips_and_refuses_to_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("MySave");
    let input = fixture("containers.json");
    let unpack = ttskit(&[
        "save",
        "unpack",
        input.to_str().unwrap(),
        "-o",
        tree.to_str().unwrap(),
    ]);
    assert_eq!(unpack.status.code(), Some(0), "{}", stderr(&unpack));

    let out = tmp.path().join("sub").join("packed.json");
    let args = [
        "save",
        "pack",
        tree.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--keep-eol",
    ];
    let output = ttskit(&args);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).starts_with("Packed "),
        "{}",
        stdout(&output)
    );
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&input).unwrap());

    // A second run must not touch the existing file.
    std::fs::write(&out, "mine").unwrap();
    let output = ttskit(&args);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("already exists"),
        "{}",
        stderr(&output)
    );
    assert_eq!(std::fs::read(&out).unwrap(), b"mine");
}

#[test]
fn save_pack_reports_errors_and_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("MySave");
    let input = fixture("containers.json");
    ttskit(&[
        "save",
        "unpack",
        input.to_str().unwrap(),
        "-o",
        tree.to_str().unwrap(),
    ]);
    std::fs::write(tree.join("stray.txt"), "x").unwrap();
    let out = tmp.path().join("packed.json");
    let output = ttskit(&[
        "save",
        "pack",
        tree.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("warning: ignored unknown file stray.txt"));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        value["warnings"],
        serde_json::json!(["ignored unknown file stray.txt"])
    );
    assert_eq!(value["bytes"], std::fs::metadata(&out).unwrap().len());
    // Default output is LF only.
    assert!(!std::fs::read(&out).unwrap().contains(&b'\r'));

    std::fs::write(tree.join("save.json"), "{").unwrap();
    let out2 = tmp.path().join("other.json");
    let output = ttskit(&[
        "save",
        "pack",
        tree.to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("save.json"), "{}", stderr(&output));
    assert!(!out2.exists());
}

fn unpack_args<'a>(save: &'a str, out: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["save", "unpack", save, "-o", out];
    args.extend_from_slice(extra);
    args
}

#[test]
fn save_unpack_force_overwrites_ttskit_files_and_keeps_unknown_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tree");
    let save = fixture("containers.json");
    let (save, outs) = (save.to_str().unwrap(), out.to_str().unwrap());
    assert_eq!(ttskit(&unpack_args(save, outs, &[])).status.code(), Some(0));
    std::fs::write(out.join("keep.txt"), "mine").unwrap();
    std::fs::write(out.join("save.json"), "edited").unwrap();

    let refused = ttskit(&unpack_args(save, outs, &[]));
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("--force"), "{}", stderr(&refused));
    assert_eq!(std::fs::read(out.join("save.json")).unwrap(), b"edited");

    let forced = ttskit(&unpack_args(save, outs, &["--force"]));
    assert_eq!(forced.status.code(), Some(0), "{}", stderr(&forced));
    let text = stdout(&forced);
    assert!(text.contains("change save.json"), "{text}");
    assert_ne!(std::fs::read(out.join("save.json")).unwrap(), b"edited");
    assert_eq!(std::fs::read(out.join("keep.txt")).unwrap(), b"mine");

    // `--yes` is an alias.
    std::fs::write(out.join("save.json"), "edited").unwrap();
    let yes = ttskit(&unpack_args(save, outs, &["--yes"]));
    assert_eq!(yes.status.code(), Some(0), "{}", stderr(&yes));
}

#[test]
fn save_unpack_dry_run_lists_the_plan_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tree");
    let save = fixture("containers.json");
    let (save, outs) = (save.to_str().unwrap(), out.to_str().unwrap());

    // Missing directory: everything would be created, nothing appears.
    let dry = ttskit(&unpack_args(save, outs, &["--dry-run"]));
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    let text = stdout(&dry);
    assert!(text.starts_with("Dry run: nothing was written."), "{text}");
    assert!(text.contains("create save.json"), "{text}");
    assert!(text.contains("Would unpack "), "{text}");
    assert!(!out.exists());

    // A non-empty directory is still refused without --force.
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("keep.txt"), "mine").unwrap();
    let refused = ttskit(&unpack_args(save, outs, &["--dry-run"]));
    assert_eq!(refused.status.code(), Some(1));

    // With --force the plan shows changes and removals.
    assert_eq!(
        ttskit(&unpack_args(save, outs, &["--force"])).status.code(),
        Some(0)
    );
    std::fs::write(out.join("save.json"), "edited").unwrap();
    std::fs::write(out.join("stale.lua"), "old").unwrap();
    let before = walk_count(&out);
    let other = fixture("minimal_save.json");
    let other = other.to_str().unwrap();
    let dry = ttskit(&unpack_args(
        other,
        outs,
        &["--force", "--clean", "--dry-run"],
    ));
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    let text = stdout(&dry);
    assert!(text.contains("change save.json"), "{text}");
    assert!(text.lines().any(|l| l.starts_with("remove ")), "{text}");
    assert!(
        !text.contains("stale.lua"),
        "unknown files are never listed: {text}"
    );
    assert_eq!(walk_count(&out), before);
    assert_eq!(std::fs::read(out.join("save.json")).unwrap(), b"edited");

    let json = ttskit(&unpack_args(
        other,
        outs,
        &["--force", "--dry-run", "--json"],
    ));
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["dry_run"], true);
    let changed = value["change"].as_array().unwrap();
    assert!(changed.contains(&serde_json::json!("save.json")));
}

#[test]
fn save_unpack_clean_removes_only_files_ttskit_created() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("tree");
    let first = fixture("containers.json");
    let second = fixture("minimal_save.json");
    let (first, second, outs) = (
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        out.to_str().unwrap(),
    );
    assert_eq!(
        ttskit(&unpack_args(first, outs, &[])).status.code(),
        Some(0)
    );
    std::fs::write(out.join("keep.txt"), "mine").unwrap();
    std::fs::write(out.join("objects").join("keep.txt"), "mine too").unwrap();

    // --clean needs --force.
    let alone = ttskit(&unpack_args(second, outs, &["--clean"]));
    assert_eq!(alone.status.code(), Some(2));

    // Without --clean stale files stay (and, as the metadata is rewritten,
    // are forgotten: a later --clean will not touch them).
    let stale = out.join("objects").join("Outer bag.bag001");
    let plain = ttskit(&unpack_args(second, outs, &["--force"]));
    assert_eq!(plain.status.code(), Some(0), "{}", stderr(&plain));
    assert!(stale.join("object.json").exists());
    let later = ttskit(&unpack_args(second, outs, &["--force", "--clean"]));
    assert!(stdout(&later).contains("0 removed"), "{}", stdout(&later));
    assert!(stale.join("object.json").exists());

    // Start over: the previous unpack is tracked, so --clean removes its leftovers.
    std::fs::remove_dir_all(&stale).unwrap();
    assert_eq!(
        ttskit(&unpack_args(first, outs, &["--force"]))
            .status
            .code(),
        Some(0)
    );
    assert!(stale.join("object.json").exists());

    let cleaned = ttskit(&unpack_args(second, outs, &["--force", "--clean"]));
    assert_eq!(cleaned.status.code(), Some(0), "{}", stderr(&cleaned));
    let text = stdout(&cleaned);
    assert!(
        text.contains("remove objects/Outer bag.bag001/object.json"),
        "{text}"
    );
    assert!(!stale.exists(), "emptied directories are removed");
    assert!(out.join("script.lua").exists());
    assert_eq!(std::fs::read(out.join("keep.txt")).unwrap(), b"mine");
    assert_eq!(
        std::fs::read(out.join("objects").join("keep.txt")).unwrap(),
        b"mine too"
    );
}

#[test]
fn save_unpack_help_documents_the_safety_flags() {
    let output = ttskit(&["save", "unpack", "--help"]);
    let text = stdout(&output);
    for needle in ["--force", "--clean", "--dry-run", "unpack.json"] {
        assert!(text.contains(needle), "{needle} missing: {text}");
    }
}

fn unpacked_tree(tmp: &std::path::Path) -> (String, String) {
    let tree = tmp.join("tree");
    let input = fixture("containers.json");
    let unpack = ttskit(&[
        "save",
        "unpack",
        input.to_str().unwrap(),
        "-o",
        tree.to_str().unwrap(),
    ]);
    assert_eq!(unpack.status.code(), Some(0), "{}", stderr(&unpack));
    let out = tmp.join("packed.json");
    (
        tree.to_str().unwrap().to_owned(),
        out.to_str().unwrap().to_owned(),
    )
}

#[test]
fn save_pack_force_overwrites_an_existing_save() {
    let tmp = tempfile::tempdir().unwrap();
    let (tree, out) = unpacked_tree(tmp.path());
    std::fs::write(&out, "old").unwrap();

    let refused = ttskit(&["save", "pack", &tree, "-o", &out]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("--force"), "{}", stderr(&refused));
    assert_eq!(std::fs::read(&out).unwrap(), b"old");

    let forced = ttskit(&["save", "pack", &tree, "-o", &out, "--force"]);
    assert_eq!(forced.status.code(), Some(0), "{}", stderr(&forced));
    assert!(
        stdout(&forced).starts_with("Packed "),
        "{}",
        stdout(&forced)
    );
    assert_ne!(std::fs::read(&out).unwrap(), b"old");
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().collect();
    assert_eq!(names.len(), 2);

    // Packing the same tree again is reported as unchanged.
    let again = ttskit(&["save", "pack", &tree, "-o", &out, "--yes"]);
    assert!(stdout(&again).contains("(unchanged)"), "{}", stdout(&again));
}

#[test]
fn save_pack_dry_run_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (tree, out) = unpacked_tree(tmp.path());

    let dry = ttskit(&["save", "pack", &tree, "-o", &out, "--dry-run"]);
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    let text = stdout(&dry);
    assert!(text.starts_with("Dry run: nothing was written."), "{text}");
    assert!(text.contains(&format!("create {out}")), "{text}");
    assert!(text.contains("Would pack "), "{text}");
    assert!(!std::path::Path::new(&out).exists());

    // An existing file still needs --force, even for a dry run.
    std::fs::write(&out, "old").unwrap();
    let refused = ttskit(&["save", "pack", &tree, "-o", &out, "--dry-run"]);
    assert_eq!(refused.status.code(), Some(1));

    let json = ttskit(&[
        "save",
        "pack",
        &tree,
        "-o",
        &out,
        "--dry-run",
        "--force",
        "--json",
    ]);
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["dry_run"], true);
    assert_eq!(value["action"], "change");
    assert_eq!(std::fs::read(&out).unwrap(), b"old");

    // Errors in the tree are still reported by a dry run.
    std::fs::write(std::path::Path::new(&tree).join("save.json"), "{").unwrap();
    let bad = ttskit(&["save", "pack", &tree, "-o", &out, "--dry-run", "--force"]);
    assert_eq!(bad.status.code(), Some(1));
}

#[test]
fn save_pack_help_documents_the_safety_flags() {
    let text = stdout(&ttskit(&["save", "pack", "--help"]));
    for needle in ["--force", "--dry-run"] {
        assert!(text.contains(needle), "{needle} missing: {text}");
    }
}

#[test]
fn save_pack_include_bundles_modules_and_names_missing_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    let lib = tmp.path().join("lib");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        tree.join("save.json"),
        r#"{"LuaScript": "file:script.lua"}"#,
    )
    .unwrap();
    std::fs::write(tree.join("script.lua"), "require(\"shared\")").unwrap();
    let out = tmp.path().join("out.json");
    let args = |extra: &[&str]| {
        let mut v = vec![
            "save",
            "pack",
            tree.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--force",
        ];
        v.extend_from_slice(extra);
        v.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let run = |extra: &[&str]| {
        let owned = args(extra);
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        ttskit(&refs)
    };

    let missing = run(&["--include", lib.to_str().unwrap()]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        stderr(&missing).contains("\"shared\""),
        "{}",
        stderr(&missing)
    );
    assert!(
        stderr(&missing).contains("script.lua"),
        "{}",
        stderr(&missing)
    );

    std::fs::write(lib.join("shared.lua"), "return 1").unwrap();
    let ok = run(&["--include", lib.to_str().unwrap()]);
    assert_eq!(ok.status.code(), Some(0), "{}", stderr(&ok));
    let packed = std::fs::read_to_string(&out).unwrap();
    assert!(packed.contains("__bundle_register"), "{packed}");
}

#[test]
fn save_pack_lua_format_selects_the_bundle_format() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    let lib = tmp.path().join("lib");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::create_dir_all(lib.join("sub")).unwrap();
    std::fs::write(
        tree.join("save.json"),
        r#"{"LuaScript": "file:script.lua"}"#,
    )
    .unwrap();
    std::fs::write(tree.join("script.lua"), "require(\"sub/shared\")").unwrap();
    std::fs::write(lib.join("sub").join("shared.lua"), "return 1").unwrap();
    let out = tmp.path().join("out.json");
    let run = |extra: &[&str]| {
        let mut args = vec![
            "save",
            "pack",
            tree.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--force",
            "--include",
            lib.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let output = ttskit(&args);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let packed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        packed
    };

    let default = run(&[]);
    let script = default["LuaScript"].as_str().unwrap();
    assert!(script.starts_with("-- Bundled by luabundle"), "{script}");
    assert!(
        script.contains("__bundle_register(\"sub.shared\""),
        "{script}"
    );
    assert_eq!(default["LuaProject"]["Format"], "Default");
    assert_eq!(run(&["--lua-format", "default"]), default);

    let legacy = run(&["--lua-format", "legacy"]);
    let script = legacy["LuaScript"].as_str().unwrap();
    assert!(script.starts_with("-- Bundled by luabundle"), "{script}");
    assert!(script.contains("legacy script format"), "{script}");
    assert!(
        script.contains("__bundle_register(\"sub/shared\""),
        "{script}"
    );
    assert!(legacy.get("LuaProject").is_none(), "{legacy}");

    let bad = ttskit(&["save", "pack", "x", "-o", "y", "--lua-format", "vscode"]);
    assert_eq!(bad.status.code(), Some(2));
}

// ---- removed commands ----

#[test]
fn removed_commands_are_unknown_subcommands() {
    for command in ["editor", "watch", "mcp"] {
        let output = ttskit(&[command, "--help"]);
        assert_eq!(output.status.code(), Some(2), "{command}");
        assert!(
            stderr(&output).contains("unrecognized subcommand"),
            "{command}: {}",
            stderr(&output)
        );
    }
}

#[cfg(not(feature = "image"))]
#[test]
fn image_info_without_image_feature_fails() {
    let output = ttskit(&["image", "info", "a.png"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--features image"));
}

#[cfg(not(feature = "image"))]
#[test]
fn image_convert_without_image_feature_fails() {
    let output = ttskit(&["image", "convert", "a.png", "--to", "png"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--features image"));
}

#[cfg(feature = "image")]
mod image_info {
    use super::*;

    fn png(path: &std::path::Path, w: u32, h: u32) {
        image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn prints_one_line_per_file_and_a_summary() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("b.png"), 4, 2);
        png(&dir.path().join("a.png"), 3, 3);
        let output = ttskit(&["image", "info", dir.path().to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(0));
        let text = stdout(&output);
        let a = text.find("a.png: png 3x3").expect(&text);
        let b = text.find("b.png: png 4x2").expect(&text);
        assert!(a < b, "sorted by path: {text}");
        assert!(text.contains("2 inspected, 0 not usable in the game, 0 unreadable"));
    }

    #[test]
    fn json_is_one_object_and_failures_set_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("a.png");
        png(&good, 2, 2);
        let bad = dir.path().join("bad.png");
        std::fs::write(&bad, b"nope").unwrap();
        let output = ttskit(&[
            "image",
            "info",
            "--json",
            good.to_str().unwrap(),
            bad.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(1));
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(value["images"].as_array().unwrap().len(), 1);
        assert_eq!(value["images"][0]["width"], 2);
        assert_eq!(value["errors"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn unusable_image_is_explained_and_sets_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let bmp = dir.path().join("a.bmp");
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3]))
            .save(&bmp)
            .unwrap();
        let output = ttskit(&["image", "info", bmp.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1));
        let text = stdout(&output);
        assert!(
            text.contains("  error: the game does not load bmp"),
            "{text}"
        );
        assert!(text.contains("1 inspected, 1 not usable in the game, 0 unreadable"));

        let json = ttskit(&["image", "info", "--json", bmp.to_str().unwrap()]);
        assert_eq!(json.status.code(), Some(1));
        let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
        assert_eq!(value["images"][0]["compatible"], false);
        assert_eq!(value["images"][0]["problems"][0]["code"], "format-rejected");
        assert_eq!(value["images"][0]["problems"][0]["severity"], "error");
    }

    #[test]
    fn warnings_do_not_set_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        // Translucent everywhere: no token can be made, but the image loads.
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 128]))
            .save(&png)
            .unwrap();
        let output = ttskit(&["image", "info", png.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(0));
        assert!(stdout(&output).contains("  warning: no fully opaque pixel"));
    }

    #[test]
    fn output_is_identical_between_runs() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("a.png"), 5, 5);
        let args = ["image", "info", "--json", dir.path().to_str().unwrap()];
        assert_eq!(ttskit(&args).stdout, ttskit(&args).stdout);
    }
}

#[cfg(not(feature = "image"))]
#[test]
fn image_build_without_the_feature_says_so() {
    let output = ttskit(&["image", "build"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no image support"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn completions_prints_a_script_for_every_shell() {
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let output = ttskit(&["completions", shell]);
        assert_eq!(output.status.code(), Some(0), "{shell}");
        let script = String::from_utf8_lossy(&output.stdout);
        assert!(script.contains("ttskit"), "{shell}: {script}");
        assert!(script.contains("completions"), "{shell}");
        assert!(output.stderr.is_empty(), "{shell}");
    }
}

#[test]
fn completions_rejects_an_unknown_shell() {
    let output = ttskit(&["completions", "nushell"]);
    assert_ne!(output.status.code(), Some(0));
}

// ---- --json contract: one JSON document on stdout, exit codes ----

/// Runs ttskit in `dir`, so no ttskit.toml of the working tree is picked up.
fn ttskit_at(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ttskit"))
        .current_dir(dir)
        .args(args)
        .env_remove("TTSKIT_BACKUP_DIR")
        .output()
        .unwrap()
}

/// The whole of stdout parsed as exactly one JSON value.
fn one_json(output: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not one JSON value ({e}):\n{}\nstderr:\n{}",
            stdout(output),
            stderr(output)
        )
    })
}

const LINT_FINDINGS: &str = r#"{ "ObjectStates": [
  { "GUID": "bbbbbb", "Nickname": "Card" },
  { "GUID": "bbbbbb", "Nickname": "Card copy" }
] }"#;
const SAVE_A: &str = r#"{ "ObjectStates": [ { "GUID": "aaaaaa", "Nickname": "A" } ] }"#;
const SAVE_B: &str = r#"{ "ObjectStates": [ { "GUID": "aaaaaa", "Nickname": "B" } ] }"#;

#[test]
fn json_success_is_one_document_and_exit_0() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("a.json"), SAVE_A).unwrap();

    // The fixture has mixed line endings: no warning text reaches stdout.
    let save = fixture("layout_edge_cases.json");
    let out = dir.join("tree");
    let unpack = ttskit_at(
        dir,
        &unpack_args(save.to_str().unwrap(), out.to_str().unwrap(), &["--json"]),
    );
    assert_eq!(unpack.status.code(), Some(0), "{}", stderr(&unpack));
    assert_eq!(one_json(&unpack)["mixed_eol"].as_array().unwrap().len(), 2);
    assert_eq!(stderr(&unpack), "");

    let diff = ttskit_at(dir, &["save", "diff", "a.json", "a.json", "--json"]);
    assert_eq!(diff.status.code(), Some(0), "{}", stderr(&diff));
    one_json(&diff);

    let rules = ttskit_at(dir, &["save", "lint", "--list-rules", "--json"]);
    assert_eq!(rules.status.code(), Some(0), "{}", stderr(&rules));
    let value = one_json(&rules);
    let rules = value["rules"].as_array().unwrap();
    assert!(rules.iter().any(|r| r["id"] == "duplicate-guid"));
    assert!(rules.iter().all(|r| r["default_severity"].is_string()));

    let scan = ttskit_at(dir, &["cloud", "scan", "a.json", "--json"]);
    assert_eq!(scan.status.code(), Some(0), "{}", stderr(&scan));
    one_json(&scan);
}

#[test]
fn json_findings_exit_3_with_one_document() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("lint.json"), LINT_FINDINGS).unwrap();
    std::fs::write(dir.join("a.json"), SAVE_A).unwrap();
    std::fs::write(dir.join("b.json"), SAVE_B).unwrap();

    let lint = ttskit_at(dir, &["save", "lint", "lint.json", "--json"]);
    assert_eq!(lint.status.code(), Some(3), "{}", stderr(&lint));
    assert!(!one_json(&lint)["findings"].as_array().unwrap().is_empty());

    let diff = ttskit_at(dir, &["save", "diff", "a.json", "b.json", "--json"]);
    assert_eq!(diff.status.code(), Some(3), "{}", stderr(&diff));
    one_json(&diff);
}

#[test]
fn json_failure_exits_1_with_an_error_on_stderr_and_nothing_on_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let out = dir.join("tree");
    let out = out.to_str().unwrap();
    let commands: [&[&str]; 6] = [
        &["save", "unpack", "missing.json", "-o", out, "--json"],
        &["save", "lint", "missing.json", "--json"],
        &["save", "diff", "missing.json", "missing.json", "--json"],
        &["save", "pack", "missing", "-o", "x.json", "--json"],
        &["cloud", "scan", "missing.json", "--json"],
        &[
            "save",
            "rewrite-urls",
            "missing.json",
            "--normalize-steam-hosts",
            "--dry-run",
            "--json",
        ],
    ];
    for args in commands {
        let output = ttskit_at(dir, args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).starts_with("error: "),
            "{args:?}: {}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "", "{args:?}");
    }
}

#[test]
fn json_usage_error_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let output = ttskit_at(tmp.path(), &["save", "lint", "x.json", "--json", "--bogus"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("--bogus"), "{}", stderr(&output));
}

#[test]
fn json_dry_run_that_would_change_something_exits_0() {
    let tmp = tempfile::tempdir().unwrap();
    let (tree, out) = unpacked_tree(tmp.path());
    let pack = ttskit_at(
        tmp.path(),
        &["save", "pack", &tree, "-o", &out, "--dry-run", "--json"],
    );
    assert_eq!(pack.status.code(), Some(0), "{}", stderr(&pack));
    let value = one_json(&pack);
    assert_eq!(value["dry_run"], true);
    assert_eq!(value["action"], "create");
    assert!(!std::path::Path::new(&out).exists());

    let save = tmp.path().join("legacy.json");
    std::fs::write(
        &save,
        r#"{ "ObjectStates": [ { "GUID": "aaaaaa", "CustomImage": { "ImageURL": "http://cloud-3.steamusercontent.com/ugc/1/AB/" } } ] }"#,
    )
    .unwrap();
    let rewrite = ttskit_at(
        tmp.path(),
        &[
            "save",
            "rewrite-urls",
            save.to_str().unwrap(),
            "--normalize-steam-hosts",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(rewrite.status.code(), Some(0), "{}", stderr(&rewrite));
    let value = one_json(&rewrite);
    assert_eq!(value["dry_run"], true);
    assert_eq!(value["values_changed"], 1);
}

#[test]
fn cloud_restore_json_lists_backups_without_steam() {
    let dir = backup_dir_with_one_backup();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(&["cloud", "restore", "--backup-dir", path, "--json"], None);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value = one_json(&output);
    assert_eq!(value["dir"], path);
    assert_eq!(
        value["backups"],
        serde_json::json!([{
            "name": "20260101T000000Z",
            "files": [
                {"name": "CloudInfo.bson", "size": 3},
                {"name": "CloudFolder.bson", "size": null},
            ],
        }])
    );

    let empty = tempfile::tempdir().unwrap();
    let output = ttskit_in(
        &[
            "cloud",
            "restore",
            "--backup-dir",
            empty.path().to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(one_json(&output)["backups"], serde_json::json!([]));
}

#[cfg(not(feature = "steam"))]
#[test]
fn cloud_restore_json_failure_leaves_stdout_empty() {
    let dir = backup_dir_with_one_backup();
    let path = dir.path().to_str().unwrap();
    let output = ttskit_in(
        &[
            "cloud",
            "restore",
            "20260101T000000Z",
            "--backup-dir",
            path,
            "--json",
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("error: "));
    assert_eq!(stdout(&output), "");
}

#[test]
fn save_rehost_help_mentions_json() {
    let text = stdout(&ttskit(&["save", "rehost", "--help"]));
    assert!(text.contains("--json"), "{text}");
}

#[test]
fn save_unpack_split_modules_writes_modules_and_reports_skipped_bundles() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = "-- prelude\n__bundle_register(\"__root\", function(require, _LOADED, __bundle_register, __bundle_modules)\nrequire(\"lib.a\")\nend)\n__bundle_register(\"lib.a\", function(require, _LOADED, __bundle_register, __bundle_modules)\nreturn 1\nend)\nreturn __bundle_require(\"__root\")\n";
    let broken =
        "__bundle_register(\"main\", function()\nend)\nreturn __bundle_require(\"__root\")";
    let save = tmp.path().join("save.json");
    let value = serde_json::json!({
        "LuaScript": bundle,
        "ObjectStates": [{"Name": "Block", "GUID": "abc123", "LuaScript": broken}],
    });
    std::fs::write(&save, serde_json::to_vec(&value).unwrap()).unwrap();
    let out = tmp.path().join("tree");
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--split-modules",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value = one_json(&output);
    let skipped = value["split_skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1, "{value}");
    assert!(
        skipped[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/script.lua"),
        "{value}"
    );
    assert!(
        skipped[0]["reason"].as_str().unwrap().contains("__root"),
        "{value}"
    );
    let module = std::fs::read_to_string(out.join("modules/lib/a.lua")).unwrap();
    assert_eq!(module, "return 1");
    let root = std::fs::read_to_string(out.join("script.lua")).unwrap();
    assert_eq!(root.trim_end(), "require(\"lib.a\")");

    // Text mode: the warning goes to stderr.
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "-o",
        tmp.path().join("tree2").to_str().unwrap(),
        "--split-modules",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("not split into modules"),
        "{}",
        stderr(&output)
    );

    // Without the flag the bundle stays whole.
    let plain = tmp.path().join("plain");
    let output = ttskit(&[
        "save",
        "unpack",
        save.to_str().unwrap(),
        "-o",
        plain.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!plain.join("modules").exists());
    assert!(
        std::fs::read_to_string(plain.join("script.lua"))
            .unwrap()
            .contains("__bundle_register(\"lib.a\"")
    );
}

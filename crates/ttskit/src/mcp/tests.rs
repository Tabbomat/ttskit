//! The server is driven over an in-memory pipe by a scripted client that
//! writes raw newline-delimited JSON-RPC lines.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

use super::*;

struct Client {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    next_id: u64,
    /// Responses read while waiting for another id.
    stash: HashMap<u64, Value>,
}

impl Client {
    async fn write(&mut self, doc: &Value) {
        let mut line = doc.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.flush().await.unwrap();
    }

    /// Send a request and return its id without waiting for the response.
    async fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        id
    }

    async fn response(&mut self, id: u64) -> Value {
        if let Some(r) = self.stash.remove(&id) {
            return r;
        }
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(Duration::from_secs(15), self.reader.read_line(&mut line))
                .await
                .expect("no response in time")
                .unwrap();
            assert!(n > 0, "the server closed the stream");
            let doc: Value = serde_json::from_str(&line).expect("a JSON-RPC line");
            assert_eq!(doc["jsonrpc"], "2.0");
            match doc["id"].as_u64() {
                Some(got) if got == id => return doc,
                Some(got) => {
                    self.stash.insert(got, doc);
                }
                None => {} // a notification from the server
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params).await;
        self.response(id).await
    }

    async fn notify(&mut self, method: &str) {
        self.write(&json!({"jsonrpc": "2.0", "method": method}))
            .await;
    }

    async fn initialize(&mut self) -> Value {
        let r = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "test-client", "version": "0"}
                }),
            )
            .await;
        self.notify("notifications/initialized").await;
        r
    }

    async fn send_call(&mut self, tool: &str, arguments: Value) -> u64 {
        self.send("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }

    /// The `result` of a tool call; panics on a protocol error.
    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let id = self.send_call(tool, arguments).await;
        let r = self.response(id).await;
        assert!(r.get("error").is_none(), "protocol error: {r}");
        r["result"].clone()
    }
}

fn is_error(result: &Value) -> bool {
    result["isError"] == true
}

/// The pretty JSON document in the first text content.
fn body(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().expect("text content");
    serde_json::from_str(text).expect("JSON text")
}

async fn attach(server: McpServer) -> Client {
    let (server_side, client_side) = tokio::io::duplex(1 << 20);
    tokio::spawn(serve_on(server, server_side));
    let (reader, writer) = tokio::io::split(client_side);
    Client {
        reader: BufReader::new(reader),
        writer,
        next_id: 0,
        stash: HashMap::new(),
    }
}

#[tokio::test]
async fn initialize_reports_name_and_tools_capability() {
    let root = tempfile::tempdir().unwrap();
    let mut client = attach(McpServer::new(resolve_root(Some(root.path())).unwrap())).await;
    let r = client.initialize().await;
    let result = &r["result"];
    assert_eq!(result["serverInfo"]["name"], "ttskit");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["capabilities"]["tools"].is_object(), "{result}");
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("not affiliated")
    );
}

#[tokio::test]
async fn tools_list_has_the_save_tools() {
    let (mut client, _root) = local(None).await;
    let r = client.request("tools/list", json!({})).await;
    let tools = r["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    // The cloud tools exist only in builds with Steam support.
    names.retain(|n| !n.starts_with("cloud_") && !n.starts_with("image_"));
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "manifest_show",
            "save_check_urls",
            "save_diff",
            "save_lint",
            "save_rewrite_urls_apply",
            "save_rewrite_urls_plan",
            "save_scan"
        ]
    );
    for t in tools {
        assert!(
            !t["description"].as_str().unwrap_or_default().is_empty(),
            "{t}"
        );
        assert!(t["inputSchema"].is_object(), "{t}");
        // Descriptions must be single lines.
        let props = t["inputSchema"]["properties"].as_object().unwrap();
        for (name, prop) in props {
            if let Some(d) = prop["description"].as_str() {
                assert!(!d.contains('\n'), "{}.{name}: {d:?}", t["name"]);
            }
        }
    }
}

#[test]
fn root_must_be_an_existing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = resolve_root(Some(dir.path())).unwrap();
    assert!(root.is_absolute());
    assert!(!root.to_string_lossy().starts_with(r"\\?\"));
    assert!(resolve_root(Some(&dir.path().join("missing"))).is_err());
    let file = dir.path().join("f.txt");
    std::fs::write(&file, "x").unwrap();
    assert!(
        resolve_root(Some(&file))
            .unwrap_err()
            .contains("not a directory")
    );
    assert!(resolve_root(None).unwrap().is_absolute());
}

// ---- resolve_in_root ----

#[test]
fn resolve_in_root_accepts_paths_inside_and_refuses_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let root = resolve_root(Some(dir.path())).unwrap();
    std::fs::create_dir_all(root.join("a").join("b")).unwrap();
    let outside = tempfile::tempdir().unwrap();

    // relative inside
    let got = resolve_in_root(&root, Path::new("a/b")).unwrap();
    assert_eq!(got, root.join("a").join("b"));
    // absolute inside
    assert_eq!(
        resolve_in_root(&root, &root.join("a")).unwrap(),
        root.join("a")
    );
    // `..` is refused even when the result is inside
    let e = resolve_in_root(&root, Path::new("a/../a/b")).unwrap_err();
    assert!(e.contains(".."), "{e}");
    assert!(resolve_in_root(&root, &root.join("a").join("..").join("a")).is_err());
    // absolute outside
    let e = resolve_in_root(&root, outside.path()).unwrap_err();
    assert!(e.contains("outside the project root"), "{e}");
    // missing
    let e = resolve_in_root(&root, Path::new("nope")).unwrap_err();
    assert!(e.contains("nope"), "{e}");
}

// ---- The save tools ----

/// A server on a fresh root, with an optional fake HTTP client.
async fn local(fetcher: Option<save_tools::FetcherFactory>) -> (Client, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let mut server = McpServer::new(resolve_root(Some(root.path())).unwrap());
    if let Some(fetcher) = fetcher {
        server = server.with_fetcher(fetcher);
    }
    let mut client = attach(server).await;
    client.initialize().await;
    (client, root)
}

/// The text of a failed call: the `error` field of its JSON.
fn error_text(result: &Value) -> String {
    assert!(is_error(result), "expected a tool error: {result}");
    body(result)["error"]
        .as_str()
        .expect("an error text")
        .to_owned()
}

const SAVE_A: &str = r#"{
  "SaveName": "T",
  "ObjectStates": [
    { "GUID": "aaaaaa", "Nickname": "Deck", "Transform": { "posX": 5000, "posY": 1, "posZ": 0 },
      "CustomImage": { "ImageURL": "https://example.com/ok.png" } },
    { "GUID": "bbbbbb", "Nickname": "Card",
      "CustomImage": { "ImageURL": "https://example.com/dead.png" } },
    { "GUID": "bbbbbb", "Nickname": "Card copy" }
  ]
}"#;

const SAVE_B: &str = r#"{
  "SaveName": "T",
  "ObjectStates": [
    { "GUID": "aaaaaa", "Nickname": "Deck", "Transform": { "posX": 1, "posY": 1, "posZ": 0 } },
    { "GUID": "dddddd", "Nickname": "Fresh" }
  ]
}"#;

fn write(root: &tempfile::TempDir, name: &str, content: &str) {
    std::fs::write(root.path().join(name), content).unwrap();
}

/// A fake HTTP client: URLs containing "dead" answer 404, the rest 200.
struct FakeFetch;

impl ttskit_core::Fetch for FakeFetch {
    fn fetch(
        &self,
        request: &ttskit_core::FetchRequest<'_>,
    ) -> Result<ttskit_core::FetchResponse, ttskit_core::FetchError> {
        let status = if request.url.contains("dead") {
            404
        } else {
            200
        };
        Ok(ttskit_core::FetchResponse {
            status,
            ..Default::default()
        })
    }
}

fn fake_fetcher() -> save_tools::FetcherFactory {
    Arc::new(|_| Ok(Box::new(FakeFetch) as Box<dyn ttskit_core::Fetch + Send>))
}

#[tokio::test]
async fn save_scan_groups_asset_urls() {
    let (mut client, root) = local(None).await;
    write(&root, "save.json", SAVE_A);
    let r = client
        .call(
            "save_scan",
            json!({"save": "save.json", "occurrences": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["total"], 2);
    assert!(doc["hosts"].is_object(), "{doc}");
    assert!(doc.to_string().contains("https://example.com/dead.png"));

    write(&root, "bad.json", "not json");
    let r = client.call("save_scan", json!({"save": "bad.json"})).await;
    assert!(error_text(&r).contains("bad.json"));
    let r = client
        .call("save_scan", json!({"save": "missing.json"}))
        .await;
    assert!(error_text(&r).contains("missing.json"));
}

#[tokio::test]
async fn save_lint_reports_findings_as_a_normal_result() {
    let (mut client, root) = local(None).await;
    write(&root, "save.json", SAVE_A);
    let r = client.call("save_lint", json!({"save": "save.json"})).await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert!(
        doc["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "duplicate-guid"),
        "{doc}"
    );
    assert_eq!(doc["level"], "warning");

    // Options: allow the rule and raise the level.
    let r = client
        .call(
            "save_lint",
            json!({"save": "save.json", "allow": ["duplicate-guid"], "level": "error"}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["summary"]["error"], 0);

    // The project config in the root is the default; a bad one is an error.
    write(&root, "ttskit.toml", "[lint\n");
    let r = client.call("save_lint", json!({"save": "save.json"})).await;
    assert!(error_text(&r).contains("invalid config"));
    write(&root, "ttskit.toml", "");
    let r = client.call("save_lint", json!({"save": "save.json"})).await;
    assert!(!is_error(&r), "{r}");

    let r = client
        .call(
            "save_lint",
            json!({"save": "save.json", "deny": ["no-such-rule"]}),
        )
        .await;
    assert!(is_error(&r));
    let r = client
        .call("save_lint", json!({"save": "save.json", "level": "loud"}))
        .await;
    assert!(error_text(&r).contains("invalid level"));
    let r = client.call("save_lint", json!({"save": "nope.json"})).await;
    assert!(error_text(&r).contains("nope.json"));
}

#[tokio::test]
async fn save_diff_equal_and_different() {
    let (mut client, root) = local(None).await;
    write(&root, "a.json", SAVE_A);
    write(&root, "b.json", SAVE_B);

    let r = client
        .call("save_diff", json!({"old": "a.json", "new": "a.json"}))
        .await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["objects"], json!([]));

    let r = client
        .call(
            "save_diff",
            json!({"old": "a.json", "new": "b.json", "scripts": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert!(!doc["objects"].as_array().unwrap().is_empty(), "{doc}");
    assert!(doc.to_string().contains("Fresh"), "{doc}");

    let args = json!({"old": "a.json", "new": "b.json", "tolerance": -1.0});
    let r = client.call("save_diff", args).await;
    assert!(error_text(&r).contains("tolerance"));
    let args = json!({"old": "a.json", "new": "b.json", "tolerance": 10000.0});
    let r = client.call("save_diff", args).await;
    assert!(!is_error(&r), "{r}");
    let r = client
        .call("save_diff", json!({"old": "a.json", "new": "missing.json"}))
        .await;
    assert!(error_text(&r).contains("missing.json"));
}

#[tokio::test]
async fn save_check_urls_reports_dead_urls_as_a_normal_result() {
    let (mut client, root) = local(Some(fake_fetcher())).await;
    write(&root, "save.json", SAVE_A);
    let r = client
        .call(
            "save_check_urls",
            json!({"save": "save.json", "retries": 0}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["summary"]["total"], 2);
    assert_eq!(doc["summary"]["dead"], 1);
    assert_eq!(doc["summary"]["ok"], 1);
    let urls = doc["urls"].as_array().unwrap();
    let dead = urls.iter().find(|u| u["result"] == "dead").unwrap();
    assert_eq!(dead["url"], "https://example.com/dead.png");
    assert_eq!(dead["status"], 404);

    // Host filters work as in the CLI.
    let r = client
        .call(
            "save_check_urls",
            json!({"save": "save.json", "skip_host": ["example.com"]}),
        )
        .await;
    assert_eq!(body(&r)["summary"]["skipped"], 2);

    // Failures: bad arguments, an unreadable save.
    let r = client
        .call(
            "save_check_urls",
            json!({"save": "save.json", "concurrency": 0}),
        )
        .await;
    assert!(error_text(&r).contains("concurrency"));
    let r = client
        .call(
            "save_check_urls",
            json!({"save": "save.json", "timeout": 601}),
        )
        .await;
    assert!(error_text(&r).contains("timeout"));
    let r = client
        .call("save_check_urls", json!({"save": "gone.json"}))
        .await;
    assert!(error_text(&r).contains("gone.json"));
}

#[tokio::test]
async fn save_check_urls_reports_a_failing_client() {
    let failing: save_tools::FetcherFactory = Arc::new(|_| Err("no client today".to_owned()));
    let (mut client, root) = local(Some(failing)).await;
    write(&root, "save.json", SAVE_A);
    let r = client
        .call("save_check_urls", json!({"save": "save.json"}))
        .await;
    assert_eq!(error_text(&r), "no client today");
}

#[tokio::test]
async fn manifest_show_reads_the_manifest_in_the_root() {
    let (mut client, root) = local(None).await;
    // Missing: the empty manifest, as the CLI shows.
    let r = client.call("manifest_show", json!({})).await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["entries"], json!([]));

    let manifest = r#"{
  "version": 1,
  "entries": [
    {
      "path": "a.png",
      "cloud_path": "Game/a.png",
      "sha1": "0123456789ABCDEF0123456789ABCDEF01234567",
      "size": 3,
      "url": "https://example.invalid/ugc/1/0123456789ABCDEF0123456789ABCDEF01234567/"
    }
  ]
}
"#;
    write(&root, "ttskit.manifest.json", manifest);
    let r = client.call("manifest_show", json!({})).await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["entries"][0]["path"], "a.png");
    write(&root, "other.json", manifest);
    let r = client
        .call("manifest_show", json!({"manifest": "other.json"}))
        .await;
    assert_eq!(body(&r)["entries"][0]["cloud_path"], "Game/a.png");

    write(&root, "broken.json", "{");
    let r = client
        .call("manifest_show", json!({"manifest": "broken.json"}))
        .await;
    assert!(is_error(&r));
    let r = client
        .call("manifest_show", json!({"manifest": "absent.json"}))
        .await;
    assert!(is_error(&r));
}

#[tokio::test]
async fn every_save_tool_refuses_paths_outside_the_root() {
    let (mut client, root) = local(Some(fake_fetcher())).await;
    write(&root, "save.json", SAVE_A);
    let outside = tempfile::tempdir().unwrap();
    let outside_save = outside.path().join("save.json");
    std::fs::write(&outside_save, SAVE_A).unwrap();
    let outside_text = outside_save.to_str().unwrap();

    for path in ["../save.json", outside_text] {
        let calls = [
            ("save_scan", json!({"save": path})),
            ("save_lint", json!({"save": path})),
            ("save_lint", json!({"save": "save.json", "config": path})),
            ("save_diff", json!({"old": path, "new": "save.json"})),
            ("save_diff", json!({"old": "save.json", "new": path})),
            ("save_check_urls", json!({"save": path})),
            ("manifest_show", json!({"manifest": path})),
        ];
        for (tool, args) in calls {
            let r = client.call(tool, args.clone()).await;
            let error = error_text(&r);
            assert!(
                error.contains("`..`") || error.contains("outside the project root"),
                "{tool} {args}: {error}"
            );
        }
    }
}

// ---- Cloud tools ----

fn cloud_entry(name: &str, data: &[u8], folder: &str) -> ttskit_cloud::IndexEntry {
    let key = format!("{}_{name}", ttskit_cloud::sha1_hex(data));
    ttskit_cloud::IndexEntry::new(&key, name, None, Some(data.len() as u64), None, folder)
}

/// A factory that builds an in-memory cloud with a few synthetic files:
/// `a.png` in the root and `b.png` in the folder `Decks`.
fn memory_backend() -> cloud_tools::BackendFactory {
    Arc::new(|| {
        let a = cloud_entry("a.png", b"aaa", "");
        let b = cloud_entry("b.png", b"bbbb", "Decks");
        let mut index = ttskit_cloud::CloudIndex::empty();
        index.folders = vec!["Decks".into()];
        index.entries = vec![a.clone(), b.clone()];
        let cloud = ttskit_cloud::MemoryCloud::new()
            .with_file(ttskit_cloud::CLOUD_INFO_FILE, index.encode_info().unwrap())
            .with_file(
                ttskit_cloud::CLOUD_FOLDER_FILE,
                index.encode_folders().unwrap(),
            )
            .with_file(&a.key, b"aaa".to_vec())
            .with_file(&b.key, b"bbbb".to_vec());
        Ok(Box::new(cloud) as Box<dyn ttskit_cloud::CloudBackend>)
    })
}

async fn with_cloud(backend: cloud_tools::BackendFactory) -> (Client, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let server = McpServer::new(resolve_root(Some(root.path())).unwrap()).with_backend(backend);
    let mut client = attach(server).await;
    client.initialize().await;
    (client, root)
}

fn local_project(root: &tempfile::TempDir) {
    std::fs::create_dir_all(root.path().join("proj")).unwrap();
    std::fs::write(root.path().join("proj/a.png"), b"aaa").unwrap();
}

#[tokio::test]
async fn cloud_list_shows_all_files_or_one_folder() {
    let (mut client, _root) = with_cloud(memory_backend()).await;
    let r = client.call("cloud_list", json!({})).await;
    assert!(!is_error(&r), "{r}");
    let text = body(&r).to_string();
    assert!(text.contains("a.png") && text.contains("b.png"), "{text}");

    let r = client.call("cloud_list", json!({"folder": "Decks"})).await;
    assert!(!is_error(&r), "{r}");
    let text = body(&r).to_string();
    assert!(text.contains("b.png") && !text.contains("a.png"), "{text}");

    let r = client.call("cloud_list", json!({"folder": "Nope"})).await;
    assert!(error_text(&r).contains("Nope"));
}

#[tokio::test]
async fn cloud_status_in_sync_and_out_of_sync_are_normal_results() {
    let (mut client, root) = with_cloud(memory_backend()).await;
    // The cloud folder Decks holds b.png ("bbbb").
    std::fs::create_dir_all(root.path().join("decks")).unwrap();
    std::fs::write(root.path().join("decks/b.png"), b"bbbb").unwrap();
    let args = json!({"dir": "decks", "folder": "Decks"});
    let r = client.call("cloud_status", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["in_sync"], true, "{doc}");
    assert_eq!(doc["dir"], "decks");

    // An extra local file: not in sync, still not an error.
    std::fs::write(root.path().join("decks/extra.txt"), b"x").unwrap();
    let r = client.call("cloud_status", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["in_sync"], false, "{doc}");
    assert!(doc.to_string().contains("extra.txt"), "{doc}");

    // Ignore patterns from the project config in the root (the default).
    write(
        &root,
        "ttskit.toml",
        "[cloud]
folder = \"Decks\"

[local]
dir = \"decks\"
ignore = [\"*.txt\"]
",
    );
    let r = client.call("cloud_status", args.clone()).await;
    let doc = body(&r);
    assert_eq!(doc["in_sync"], true, "{doc}");
    assert_eq!(doc["ignored"]["local"], 1, "{doc}");

    // An explicit config wins over the default; a bad one is an error.
    write(
        &root,
        "other.toml",
        "[cloud]
folder = \"Decks\"

[local]
dir = \"decks\"
",
    );
    let mut with_config = args.clone();
    with_config["config"] = json!("other.toml");
    let r = client.call("cloud_status", with_config).await;
    assert_eq!(body(&r)["in_sync"], false);
    write(
        &root, "bad.toml", "[local
",
    );
    let r = client
        .call(
            "cloud_status",
            json!({"dir": "decks", "folder": "Decks", "config": "bad.toml"}),
        )
        .await;
    assert!(is_error(&r));
    let r = client
        .call("cloud_status", json!({"dir": "missing-dir"}))
        .await;
    assert!(is_error(&r));
}

#[tokio::test]
async fn cloud_status_refuses_paths_outside_the_root() {
    let (mut client, root) = with_cloud(memory_backend()).await;
    local_project(&root);
    let outside = tempfile::tempdir().unwrap();
    let outside_text = outside.path().to_str().unwrap();
    for path in ["..", outside_text] {
        for args in [json!({"dir": path}), json!({"dir": "proj", "config": path})] {
            let r = client.call("cloud_status", args.clone()).await;
            let error = error_text(&r);
            assert!(
                error.contains("`..`") || error.contains("outside the project root"),
                "{args}: {error}"
            );
        }
    }
}

#[tokio::test]
async fn a_failing_backend_factory_is_a_tool_error() {
    let failing: cloud_tools::BackendFactory = Arc::new(|| Err("Steam is not running".to_owned()));
    let (mut client, root) = with_cloud(failing).await;
    local_project(&root);
    let r = client.call("cloud_list", json!({})).await;
    assert_eq!(error_text(&r), "Steam is not running");
    let r = client.call("cloud_status", json!({"dir": "proj"})).await;
    assert_eq!(error_text(&r), "Steam is not running");
    // The server keeps working.
    let r = client.call("manifest_show", json!({})).await;
    assert!(!is_error(&r), "{r}");
}

#[tokio::test]
async fn cloud_calls_do_not_overlap() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let active = Arc::new(AtomicUsize::new(0));
    let overlapped = Arc::new(AtomicUsize::new(0));
    let (a, o) = (active.clone(), overlapped.clone());
    let slow: cloud_tools::BackendFactory = Arc::new(move || {
        if a.fetch_add(1, Ordering::SeqCst) > 0 {
            o.fetch_add(1, Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(150));
        let result = memory_backend()();
        a.fetch_sub(1, Ordering::SeqCst);
        result
    });
    let (mut client, _root) = with_cloud(slow).await;
    let first = client.send_call("cloud_list", json!({})).await;
    let second = client.send_call("cloud_list", json!({})).await;
    for id in [first, second] {
        let r = client.response(id).await;
        assert!(r["result"]["isError"] != true, "{r}");
    }
    assert_eq!(overlapped.load(Ordering::SeqCst), 0);
}

#[test]
fn the_cloud_tools_are_dropped_without_a_backend() {
    let cloud = [
        "cloud_delete_plan",
        "cloud_delete_apply",
        "cloud_list",
        "cloud_status",
        "cloud_upload_plan",
        "cloud_upload_apply",
        "cloud_sync_push_plan",
        "cloud_sync_push_apply",
        "cloud_sync_pull_plan",
        "cloud_sync_pull_apply",
    ];
    let with = cloud_tools::with_cloud_tools(McpServer::tool_router(), true);
    let without = cloud_tools::with_cloud_tools(McpServer::tool_router(), false);
    for name in cloud {
        assert!(with.has_route(name), "{name}");
        assert!(!without.has_route(name), "{name}");
    }
    // Everything else stays.
    assert!(without.has_route("save_scan") && without.has_route("save_diff"));
    assert_eq!(with.list_all().len(), without.list_all().len() + 10);
}

#[tokio::test]
async fn the_production_server_lists_cloud_tools_only_with_steam_support() {
    let (mut client, _root) = local(None).await;
    let r = client.request("tools/list", json!({})).await;
    let listed = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "cloud_list");
    assert_eq!(listed, cfg!(feature = "steam"));
}

#[tokio::test]
async fn the_cloud_tools_are_listed_with_a_backend() {
    let (mut client, _root) = with_cloud(memory_backend()).await;
    let r = client.request("tools/list", json!({})).await;
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"cloud_list") && names.contains(&"cloud_status"));
    assert_eq!(names.len(), 17 + 3 * usize::from(cfg!(feature = "image")));
}

// ---- Image tool ----

#[test]
fn the_image_tool_is_dropped_without_image_support() {
    let with = image_tools::with_image_tools(McpServer::tool_router(), true);
    let without = image_tools::with_image_tools(McpServer::tool_router(), false);
    for name in ["image_check", "image_build_plan", "image_build_apply"] {
        assert!(with.has_route(name), "{name}");
        assert!(!without.has_route(name), "{name}");
    }
    assert!(without.has_route("save_scan") && without.has_route("save_diff"));
    assert_eq!(with.list_all().len(), without.list_all().len() + 3);
    // The server gates on the build's feature.
    assert_eq!(image_tools::available(), cfg!(feature = "image"));
}

#[tokio::test]
async fn the_production_server_lists_image_check_only_with_image_support() {
    let (mut client, _root) = local(None).await;
    let r = client.request("tools/list", json!({})).await;
    let listed = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "image_check");
    assert_eq!(listed, cfg!(feature = "image"));
}

#[cfg(feature = "image")]
fn png(root: &tempfile::TempDir, name: &str, w: u32, h: u32) {
    let path = root.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    ::image::RgbImage::from_pixel(w, h, ::image::Rgb([1, 2, 3]))
        .save(path)
        .unwrap();
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_check_reports_findings_as_a_normal_result() {
    let (mut client, root) = local(None).await;
    png(&root, "ok.png", 16, 8);
    png(&root, "big.png", 40, 8);

    let r = client
        .call("image_check", json!({"inputs": ["ok.png"]}))
        .await;
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["images"].as_array().unwrap().len(), 1);
    assert_eq!(doc["images"][0]["findings"], json!([]));
    assert_eq!(doc["errors"], json!([]));
    assert_eq!(doc["max_side"], 4096);

    let r = client
        .call(
            "image_check",
            json!({"inputs": ["big.png"], "max_side": 32}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(body(&r).to_string().contains("side-too-long"), "{r}");

    // max_bytes as text and as a number.
    for max_bytes in [json!("1"), json!(1)] {
        let r = client
            .call(
                "image_check",
                json!({"inputs": ["ok.png"], "max_bytes": max_bytes}),
            )
            .await;
        assert!(!is_error(&r), "{r}");
        let doc = body(&r);
        assert_eq!(doc["max_bytes"], 1);
        assert!(!doc["images"][0]["findings"].as_array().unwrap().is_empty());
    }
    let r = client
        .call(
            "image_check",
            json!({"inputs": ["ok.png"], "max_bytes": "2m"}),
        )
        .await;
    assert_eq!(body(&r)["max_bytes"], 2 << 20);
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_check_scans_directories() {
    let (mut client, root) = local(None).await;
    png(&root, "art/a.png", 8, 8);
    png(&root, "art/deep/b.png", 8, 8);
    let r = client.call("image_check", json!({"inputs": ["art"]})).await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["images"].as_array().unwrap().len(), 2);
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_check_failures_are_tool_errors() {
    let (mut client, root) = local(None).await;
    png(&root, "ok.png", 8, 8);
    std::fs::create_dir_all(root.path().join("empty")).unwrap();

    let r = client
        .call("image_check", json!({"inputs": ["missing.png"]}))
        .await;
    assert!(error_text(&r).contains("missing.png"));
    let r = client.call("image_check", json!({"inputs": []})).await;
    assert!(error_text(&r).contains("inputs"));
    let r = client
        .call("image_check", json!({"inputs": ["empty"]}))
        .await;
    assert!(error_text(&r).contains("no image files"));
    let r = client
        .call(
            "image_check",
            json!({"inputs": ["ok.png"], "max_bytes": "12x"}),
        )
        .await;
    assert!(error_text(&r).contains("invalid size"));
    let r = client
        .call("image_check", json!({"inputs": ["ok.png"], "max_side": 0}))
        .await;
    assert!(error_text(&r).contains("max_side"));
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_check_lists_unreadable_files_in_the_result() {
    let (mut client, root) = local(None).await;
    png(&root, "art/ok.png", 8, 8);
    write(&root, "art/broken.png", "not an image");
    let r = client.call("image_check", json!({"inputs": ["art"]})).await;
    // The CLI prints the JSON and then exits with status 1; the tool keeps
    // the JSON as a normal result.
    assert!(!is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["errors"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(doc["images"].as_array().unwrap().len(), 1, "{doc}");
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_check_refuses_paths_outside_the_root() {
    let (mut client, root) = local(None).await;
    png(&root, "ok.png", 8, 8);
    let outside = tempfile::tempdir().unwrap();
    png(&outside, "out.png", 8, 8);
    let outside_png = outside.path().join("out.png");
    for path in ["../out.png", outside_png.to_str().unwrap()] {
        for inputs in [json!([path]), json!(["ok.png", path])] {
            let r = client.call("image_check", json!({"inputs": inputs})).await;
            let error = error_text(&r);
            assert!(
                error.contains("`..`") || error.contains("outside the project root"),
                "{path}: {error}"
            );
        }
    }
}

#[cfg(not(feature = "image"))]
#[tokio::test]
async fn a_build_without_image_support_has_no_image_check() {
    // Not listed, and calling it by name fails as an unknown tool.
    let (mut client, _root) = local(None).await;
    let id = client
        .send_call("image_check", json!({"inputs": ["a.png"]}))
        .await;
    let r = client.response(id).await;
    assert!(
        r.get("error").is_some() || r["result"]["isError"] == true,
        "{r}"
    );
}

// ---- Plan/apply tools ----

const OLD_URL: &str = "https://old.example/a.png";
const NEW_URL: &str = "https://new.example/a.png";

const URL_SAVE: &str = r#"{
  "SaveName": "T",
  "ObjectStates": [
    { "GUID": "aaaaaa", "Nickname": "Deck", "CustomImage": { "ImageURL": "https://old.example/a.png" } }
  ]
}"#;

async fn rewrite_project() -> (Client, tempfile::TempDir) {
    let (client, root) = local(None).await;
    write(&root, "save.json", URL_SAVE);
    write(&root, "map.tsv", &format!("{OLD_URL}\t{NEW_URL}\n"));
    (client, root)
}

fn read(root: &tempfile::TempDir, name: &str) -> String {
    std::fs::read_to_string(root.path().join(name)).unwrap()
}

fn rewrite_args(extra: Value) -> Value {
    let mut args = json!({"save": "save.json", "map": "map.tsv"});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    args
}

/// The fingerprint of a successful plan call.
async fn plan_print(client: &mut Client, tool: &str, args: Value) -> String {
    let r = client.call(tool, args).await;
    assert!(!is_error(&r), "{r}");
    let print = body(&r)["fingerprint"].as_str().unwrap().to_owned();
    assert_eq!(print.len(), 16);
    print
}

fn with_confirmation(mut args: Value, print: &str, confirm: Value) -> Value {
    args["fingerprint"] = json!(print);
    args["confirm"] = confirm;
    args
}

#[tokio::test]
async fn rewrite_plan_changes_nothing_and_apply_writes_the_new_save() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({"out": "new.json"}));

    let r = client.call("save_rewrite_urls_plan", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["values_changed"], 1, "{plan}");
    assert_eq!(plan["output_exists"], false);
    assert_eq!(plan["written"], false);
    assert!(
        plan["next"]
            .as_str()
            .unwrap()
            .contains("save_rewrite_urls_apply")
    );
    assert!(!root.path().join("new.json").exists());
    assert_eq!(read(&root, "save.json"), URL_SAVE);
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["written"], true);
    let written = read(&root, "new.json");
    assert!(written.contains(NEW_URL) && !written.contains(OLD_URL));
    assert_eq!(read(&root, "save.json"), URL_SAVE);
}

#[tokio::test]
async fn rewrite_apply_refuses_without_confirmation_or_with_a_wrong_fingerprint() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({"out": "new.json"}));
    let print = plan_print(&mut client, "save_rewrite_urls_plan", args.clone()).await;

    let mut no_confirm = args.clone();
    no_confirm["fingerprint"] = json!(print);
    let mut no_print = args.clone();
    no_print["confirm"] = json!(true);
    let refused = [
        no_confirm,
        no_print,
        with_confirmation(args.clone(), &print, json!(false)),
        with_confirmation(args.clone(), &print, json!("true")),
        with_confirmation(args.clone(), "0000000000000000", json!(true)),
        with_confirmation(args.clone(), "", json!(true)),
    ];
    for call in refused {
        let r = client.call("save_rewrite_urls_apply", call.clone()).await;
        assert!(is_error(&r), "{call}: {r}");
        assert!(!root.path().join("new.json").exists(), "{call}");
    }
}

#[tokio::test]
async fn rewrite_apply_refuses_when_the_state_changed_since_the_plan() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({"out": "new.json"}));
    let print = plan_print(&mut client, "save_rewrite_urls_plan", args.clone()).await;

    // Another mapping, so the plan differs.
    write(
        &root,
        "map.tsv",
        &format!("{OLD_URL}\thttps://other.example/a.png\n"),
    );
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args.clone(), &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    let doc = body(&r);
    assert_eq!(doc["applied"], false);
    let fresh = doc["plan"]["fingerprint"].as_str().unwrap();
    assert_ne!(fresh, print);
    assert!(!root.path().join("new.json").exists());

    // With the fresh fingerprint it goes through.
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, fresh, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(read(&root, "new.json").contains("other.example"));
}

#[tokio::test]
async fn rewrite_apply_refuses_when_the_save_changed_even_if_the_plan_text_is_equal() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({"out": "new.json"}));
    let print = plan_print(&mut client, "save_rewrite_urls_plan", args.clone()).await;
    // Same URL, other nickname: the counts in the plan do not change.
    write(
        &root,
        "save.json",
        &URL_SAVE.replace("\"Deck\"", "\"Deck2\""),
    );
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(is_error(&r));
    assert!(!root.path().join("new.json").exists());
}

#[tokio::test]
async fn rewrite_without_an_output_is_a_plan_but_cannot_be_applied() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({}));
    let r = client.call("save_rewrite_urls_plan", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["will_write"], false);
    let print = body(&r)["fingerprint"].as_str().unwrap().to_owned();
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("nothing to write"));
    assert_eq!(read(&root, "save.json"), URL_SAVE);

    // Both out and in_place is a mistake.
    let both = rewrite_args(json!({"out": "x.json", "in_place": true}));
    let r = client.call("save_rewrite_urls_plan", both).await;
    assert!(is_error(&r));
}

#[tokio::test]
async fn rewrite_in_place_and_overwriting_an_output_need_confirmation() {
    let (mut client, root) = rewrite_project().await;
    let args = rewrite_args(json!({"in_place": true}));
    let r = client.call("save_rewrite_urls_plan", args.clone()).await;
    assert_eq!(body(&r)["would_overwrite"], true);
    let print = body(&r)["fingerprint"].as_str().unwrap().to_owned();
    assert_eq!(read(&root, "save.json"), URL_SAVE);
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args.clone(), &print, json!(false)),
        )
        .await;
    assert!(is_error(&r));
    assert_eq!(read(&root, "save.json"), URL_SAVE);
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(read(&root, "save.json").contains(NEW_URL));

    // An existing --out is overwritten, but only on apply.
    write(&root, "save.json", URL_SAVE);
    write(&root, "existing.json", "old content");
    let args = rewrite_args(json!({"out": "existing.json"}));
    let r = client.call("save_rewrite_urls_plan", args.clone()).await;
    assert_eq!(body(&r)["output_exists"], true);
    assert_eq!(body(&r)["would_overwrite"], true);
    assert_eq!(read(&root, "existing.json"), "old content");
    let print = body(&r)["fingerprint"].as_str().unwrap().to_owned();
    let r = client
        .call(
            "save_rewrite_urls_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(read(&root, "existing.json").contains(NEW_URL));

    // The input itself as --out is refused by the command.
    let args = rewrite_args(json!({"out": "save.json"}));
    let r = client.call("save_rewrite_urls_plan", args).await;
    assert!(is_error(&r));
}

#[tokio::test]
async fn rewrite_tools_refuse_paths_outside_the_root() {
    let (mut client, root) = rewrite_project().await;
    let outside = tempfile::tempdir().unwrap();
    let outside_save = outside.path().join("save.json");
    std::fs::write(&outside_save, URL_SAVE).unwrap();
    std::fs::write(outside.path().join("map.tsv"), "").unwrap();
    std::fs::write(outside.path().join("m.json"), "{}").unwrap();
    let outside_dir = outside.path().to_str().unwrap().to_owned();
    let outside_file = |name: &str| outside.path().join(name).to_str().unwrap().to_owned();
    let cases = [
        rewrite_args(json!({"save": "../save.json"})),
        rewrite_args(json!({"save": outside_save.to_str().unwrap()})),
        rewrite_args(json!({"map": "../map.tsv"})),
        rewrite_args(json!({"map": outside_file("map.tsv")})),
        rewrite_args(json!({"from_manifest": "../m.json"})),
        rewrite_args(json!({"from_manifest": outside_file("m.json")})),
        rewrite_args(json!({"out": "../new.json"})),
        rewrite_args(json!({"out": "sub/../../new.json"})),
        rewrite_args(json!({"out": outside_file("new.json")})),
        rewrite_args(json!({"out": outside_dir})),
    ];
    for args in cases {
        for tool in ["save_rewrite_urls_plan", "save_rewrite_urls_apply"] {
            let mut call = args.clone();
            if tool.ends_with("apply") {
                call = with_confirmation(call, "0000000000000000", json!(true));
            }
            let r = client.call(tool, call.clone()).await;
            let error = error_text(&r);
            assert!(
                error.contains("`..`")
                    || error.contains("outside the project root")
                    || error.contains("must name a file"),
                "{tool} {args}: {error}"
            );
        }
    }
    assert!(!outside.path().join("new.json").exists());
    assert!(!root.path().join("new.json").exists());

    // A directory that does not exist, and a plain failure.
    let r = client
        .call(
            "save_rewrite_urls_plan",
            rewrite_args(json!({"out": "nodir/new.json"})),
        )
        .await;
    assert!(is_error(&r));
    let r = client
        .call(
            "save_rewrite_urls_plan",
            json!({"save": "save.json", "out": "o.json"}),
        )
        .await;
    assert!(error_text(&r).contains("nothing to do"));
}

#[test]
fn output_paths_are_resolved_inside_the_root() {
    let root = tempfile::tempdir().unwrap();
    let base = resolve_root(Some(root.path())).unwrap();
    std::fs::create_dir(base.join("sub")).unwrap();
    let ok = resolve_output_in_root(&base, Path::new("sub/new.json")).unwrap();
    assert_eq!(ok, base.join("sub").join("new.json"));
    assert!(resolve_output_in_root(&base, Path::new("new.json")).is_ok());
    assert!(resolve_output_in_root(&base, &base.join("abs.json")).is_ok());
    for bad in ["..", "../x.json", "sub/..", "", "."] {
        assert!(
            resolve_output_in_root(&base, Path::new(bad)).is_err(),
            "{bad}"
        );
    }
}

// Image build pair: only listed (and testable) with image support.

#[cfg(feature = "image")]
const BOARDS: &str = r#"
[[image.pipeline]]
src = "art/boards/*.png"
out = "assets/Boards"
steps = [{ op = "resize", max-side = 32 }, { op = "optimize" }]
"#;

#[cfg(feature = "image")]
fn board(root: &tempfile::TempDir, name: &str, seed: u8) {
    let path = root.path().join("art/boards").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    ::image::RgbaImage::from_fn(64, 64, |x, y| {
        if (x / 8 + y / 8) % 2 == 0 {
            ::image::Rgba([200, seed, 30, 255])
        } else {
            ::image::Rgba([10, 10, seed, 255])
        }
    })
    .save(path)
    .unwrap();
}

#[cfg(feature = "image")]
async fn image_project() -> (Client, tempfile::TempDir) {
    let (client, root) = local(None).await;
    board(&root, "a.png", 100);
    board(&root, "b.png", 150);
    write(&root, "ttskit.toml", BOARDS);
    (client, root)
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_build_plan_writes_nothing_and_apply_builds() {
    let (mut client, root) = image_project().await;
    let r = client.call("image_build_plan", json!({})).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["plan"]["jobs"].as_array().unwrap().len(), 2);
    assert!(plan["next"].as_str().unwrap().contains("image_build_apply"));
    assert!(!root.path().join("assets").exists());
    assert!(!root.path().join("ttskit-image.lock.json").exists());
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["ok"], true);
    assert_eq!(result["dry_run"], false);
    let built = root.path().join("assets/Boards/a.png");
    assert_eq!(::image::open(&built).unwrap().width(), 32);
    assert!(root.path().join("assets/Boards/b.png").exists());
    assert!(root.path().join("ttskit-image.lock.json").exists());

    // Nothing left to build: the new plan differs from the old one.
    let again = client.call("image_build_plan", json!({})).await;
    assert_ne!(body(&again)["fingerprint"], json!(print));
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_build_apply_refuses_without_confirmation_or_after_changes() {
    let (mut client, root) = image_project().await;
    let print = plan_print(&mut client, "image_build_plan", json!({})).await;
    for call in [
        json!({"fingerprint": print}),
        json!({"fingerprint": print, "confirm": false}),
        json!({"confirm": true}),
        json!({"fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("image_build_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert!(!root.path().join("assets").exists());

    // A new source image after the plan changes the plan.
    board(&root, "c.png", 200);
    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(
        body(&r)["plan"]["plan"]["jobs"].as_array().unwrap().len(),
        3
    );
    assert!(!root.path().join("assets").exists());
    assert!(!root.path().join("ttskit-image.lock.json").exists());
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_build_failures_and_paths() {
    let (mut client, root) = image_project().await;
    // A broken source: the build fails for it, the other image is built.
    write(&root, "art/boards/broken.png", "not an image");
    let print = plan_print(&mut client, "image_build_plan", json!({})).await;
    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(is_error(&r), "{r}");
    let doc = body(&r);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["applied"], true);
    assert!(root.path().join("assets/Boards/a.png").exists());

    // The config must be inside the root and exist.
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("ttskit.toml"), BOARDS).unwrap();
    let absolute = outside.path().join("ttskit.toml");
    for config in ["../ttskit.toml", absolute.to_str().unwrap()] {
        for tool in ["image_build_plan", "image_build_apply"] {
            let r = client
                .call(
                    tool,
                    json!({"config": config, "fingerprint": "00", "confirm": true}),
                )
                .await;
            let error = error_text(&r);
            assert!(
                error.contains("`..`") || error.contains("outside the project root"),
                "{tool} {config}: {error}"
            );
        }
    }
    let r = client
        .call("image_build_plan", json!({"config": "missing.toml"}))
        .await;
    assert!(is_error(&r));
}

#[cfg(not(feature = "image"))]
#[tokio::test]
async fn the_image_build_tools_are_not_listed_without_image_support() {
    let (mut client, _root) = local(None).await;
    let r = client.request("tools/list", json!({})).await;
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"save_rewrite_urls_plan"));
    assert!(names.contains(&"save_rewrite_urls_apply"));
    assert!(!names.iter().any(|n| n.starts_with("image_")));
}

// ---- Cloud plan/apply tools ----

/// An in-memory cloud whose state lives across backend calls, so that a plan
/// and an apply (two calls) see the same cloud.
#[derive(Clone)]
struct SharedCloud(Arc<std::sync::Mutex<ttskit_cloud::MemoryCloud>>);

impl SharedCloud {
    fn new(cloud: ttskit_cloud::MemoryCloud) -> Self {
        Self(Arc::new(std::sync::Mutex::new(cloud)))
    }

    fn with<R>(&self, f: impl FnOnce(&mut ttskit_cloud::MemoryCloud) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }

    fn factory(&self) -> cloud_tools::BackendFactory {
        let shared = self.clone();
        Arc::new(move || Ok(Box::new(shared.clone()) as Box<dyn ttskit_cloud::CloudBackend>))
    }

    fn names(&self) -> Vec<String> {
        self.with(|c| c.file_names())
    }
}

impl ttskit_cloud::CloudBackend for SharedCloud {
    fn list(&self) -> Result<Vec<ttskit_cloud::CloudFile>, ttskit_cloud::CloudError> {
        self.with(|c| c.list())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, ttskit_cloud::CloudError> {
        self.with(|c| c.read(name))
    }
    fn write(&mut self, name: &str, data: &[u8]) -> Result<(), ttskit_cloud::CloudError> {
        self.with(|c| c.write(name, data))
    }
    fn delete(&mut self, name: &str) -> Result<(), ttskit_cloud::CloudError> {
        self.with(|c| c.delete(name))
    }
    fn share(&mut self, name: &str) -> Result<ttskit_cloud::UgcHandle, ttskit_cloud::CloudError> {
        self.with(|c| c.share(name))
    }
    fn quota(&self) -> Result<ttskit_cloud::Quota, ttskit_cloud::CloudError> {
        self.with(|c| c.quota())
    }
}

/// A cloud with an index and the given `(name, content, folder)` files.
fn seeded_cloud(files: &[(&str, &[u8], &str)]) -> SharedCloud {
    let mut index = ttskit_cloud::CloudIndex::empty();
    index.folders = vec!["Game".into()];
    let mut cloud = ttskit_cloud::MemoryCloud::new();
    for (name, data, folder) in files {
        let entry = cloud_entry(name, data, folder);
        cloud = cloud.with_file(&entry.key, data.to_vec());
        index.entries.push(entry);
    }
    SharedCloud::new(
        cloud
            .with_file(ttskit_cloud::CLOUD_INFO_FILE, index.encode_info().unwrap())
            .with_file(
                ttskit_cloud::CLOUD_FOLDER_FILE,
                index.encode_folders().unwrap(),
            ),
    )
}

/// A client, a root and a backup directory outside the root.
async fn cloud_project(cloud: &SharedCloud) -> (Client, tempfile::TempDir, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let server = McpServer::new(resolve_root(Some(root.path())).unwrap())
        .with_backend(cloud.factory())
        .with_local_dir(test_local_dir())
        .with_backup_dir(backups.path().to_owned());
    let mut client = attach(server).await;
    client.initialize().await;
    write(
        &root,
        "ttskit.toml",
        "[cloud]\nfolder = \"Game\"\n\n[local]\ndir = \"src\"\n",
    );
    std::fs::create_dir_all(root.path().join("src")).unwrap();
    (client, root, backups)
}

fn entries_of(dir: &tempfile::TempDir) -> usize {
    std::fs::read_dir(dir.path()).unwrap().count()
}

/// Another client adds a file (and its index entry) to the cloud.
fn add_cloud_file(cloud: &SharedCloud, name: &str, data: &[u8], folder: &str) {
    use ttskit_cloud::CloudBackend as _;
    let mut index = ttskit_cloud::CloudIndex::load(cloud).unwrap();
    let entry = cloud_entry(name, data, folder);
    index.entries.push(entry.clone());
    let mut backend = cloud.clone();
    backend.write(&entry.key, data).unwrap();
    backend
        .write(ttskit_cloud::CLOUD_INFO_FILE, &index.encode_info().unwrap())
        .unwrap();
    backend
        .write(
            ttskit_cloud::CLOUD_FOLDER_FILE,
            &index.encode_folders().unwrap(),
        )
        .unwrap();
}

/// Everything a plan call must leave alone.
struct Snapshot {
    cloud: Vec<String>,
    backups: usize,
    manifest: bool,
    src: Vec<String>,
}

fn snapshot(
    cloud: &SharedCloud,
    root: &tempfile::TempDir,
    backups: &tempfile::TempDir,
) -> Snapshot {
    let mut src: Vec<String> = std::fs::read_dir(root.path().join("src"))
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            format!(
                "{}={:?}",
                e.file_name().to_string_lossy(),
                std::fs::read(e.path()).unwrap()
            )
        })
        .collect();
    src.sort();
    Snapshot {
        cloud: cloud.names(),
        backups: entries_of(backups),
        manifest: root.path().join("ttskit.manifest.json").exists(),
        src,
    }
}

fn assert_unchanged(before: &Snapshot, after: &Snapshot) {
    assert_eq!(before.cloud, after.cloud);
    assert_eq!(before.backups, after.backups);
    assert_eq!(before.manifest, after.manifest);
    assert_eq!(before.src, after.src);
}

const SYNC_PAIRS: [(&str, &str); 2] = [
    ("cloud_sync_push_plan", "cloud_sync_push_apply"),
    ("cloud_sync_pull_plan", "cloud_sync_pull_apply"),
];

#[tokio::test]
async fn cloud_upload_plan_changes_nothing_and_apply_uploads() {
    let cloud = seeded_cloud(&[]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/new.png", "hello");
    let before = snapshot(&cloud, &root, &backups);
    let args = json!({"file": "src/new.png", "folder": "Game"});

    let r = client.call("cloud_upload_plan", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["name"], "new.png");
    assert_eq!(plan["write"], true, "{plan}");
    assert_eq!(plan["dry_run"], true);
    assert!(
        plan["next"]
            .as_str()
            .unwrap()
            .contains("cloud_upload_apply")
    );
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "cloud_upload_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["done"], true);
    assert_eq!(result["dry_run"], false);
    let key = result["cloud_name"].as_str().unwrap();
    assert!(
        cloud.names().iter().any(|n| n == key),
        "{:?}",
        cloud.names()
    );
    assert_eq!(cloud.with(|c| c.contents(key)).unwrap(), b"hello");
    // The manifest next to the config records it, and the index was backed up.
    assert!(read(&root, "ttskit.manifest.json").contains("new.png"));
    assert!(entries_of(&backups) > before.backups);
}

#[tokio::test]
async fn cloud_upload_apply_is_refused_without_confirmation_or_after_changes() {
    let cloud = seeded_cloud(&[]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/new.png", "hello");
    let args = json!({"file": "src/new.png", "folder": "Game"});
    let print = plan_print(&mut client, "cloud_upload_plan", args.clone()).await;
    let before = snapshot(&cloud, &root, &backups);

    let mut no_confirm = args.clone();
    no_confirm["fingerprint"] = json!(print);
    let mut no_print = args.clone();
    no_print["confirm"] = json!(true);
    for call in [
        no_confirm,
        no_print,
        with_confirmation(args.clone(), &print, json!(false)),
        with_confirmation(args.clone(), "0000000000000000", json!(true)),
    ] {
        let r = client.call("cloud_upload_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // The file changes after the plan (same size).
    write(&root, "src/new.png", "HELLO");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_upload_apply",
            with_confirmation(args.clone(), &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_ne!(body(&r)["plan"]["fingerprint"], json!(print));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // The cloud changes after the plan: the same name is there already.
    write(&root, "src/new.png", "hello");
    let print = plan_print(&mut client, "cloud_upload_plan", args.clone()).await;
    add_cloud_file(&cloud, "new.png", b"other", "Game");
    let r = client
        .call(
            "cloud_upload_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
}

#[tokio::test]
async fn cloud_sync_push_plan_changes_nothing_and_apply_uploads_new_files() {
    let cloud = seeded_cloud(&[("old.png", b"old", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/new.png", "fresh");
    write(&root, "src/old.png", "different");
    let before = snapshot(&cloud, &root, &backups);

    let r = client.call("cloud_sync_push_plan", json!({})).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    let steps = plan["plan"]["steps"].as_array().unwrap();
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == "new.png" && s["action"] == "upload")
    );
    // A changed file needs prune, which is not offered: it is listed, not pushed.
    assert!(steps.iter().any(|s| s["reason"] == "needs_prune"), "{plan}");
    assert_eq!(plan["plan"]["prune"], false);
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["uploaded"], json!(["new.png"]), "{result}");
    assert_eq!(result["deleted"], json!([]));
    let key = format!("{}_new.png", ttskit_cloud::sha1_hex(b"fresh"));
    assert_eq!(cloud.with(|c| c.contents(&key)).unwrap(), b"fresh");
    assert!(cloud.names().iter().any(|n| n.ends_with("_old.png")));
    assert!(entries_of(&backups) > before.backups);
    assert!(read(&root, "ttskit.manifest.json").contains("new.png"));
}

#[tokio::test]
async fn cloud_sync_push_apply_is_refused_without_confirmation_or_after_changes() {
    let cloud = seeded_cloud(&[]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/a.png", "aaa");
    let print = plan_print(&mut client, "cloud_sync_push_plan", json!({})).await;
    let before = snapshot(&cloud, &root, &backups);
    for call in [
        json!({"fingerprint": print}),
        json!({"fingerprint": print, "confirm": false}),
        json!({"confirm": true}),
        json!({"fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("cloud_sync_push_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // A local file changes (same name and size) after the plan.
    write(&root, "src/a.png", "AAA");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert!(body(&r)["plan"]["fingerprint"].is_string());
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // A cloud file appears after the plan.
    write(&root, "src/a.png", "aaa");
    let print = plan_print(&mut client, "cloud_sync_push_plan", json!({})).await;
    add_cloud_file(&cloud, "extra.png", b"x", "Game");
    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed") || is_error(&r));
}

#[tokio::test]
async fn cloud_sync_with_conflicts_is_a_plan_but_never_applied() {
    // Two index entries for one name in the cloud folder: a collision.
    let cloud = seeded_cloud(&[("a.png", b"one", "Game"), ("a.png", b"two", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/a.png", "local");
    let before = snapshot(&cloud, &root, &backups);
    for (plan_tool, apply_tool) in SYNC_PAIRS {
        let r = client.call(plan_tool, json!({})).await;
        assert!(!is_error(&r), "{plan_tool}: {r}");
        let plan = body(&r);
        assert_eq!(plan["plan"]["has_conflicts"], true, "{plan}");
        assert!(plan["blocked"].as_str().unwrap().contains("conflict"));
        let print = plan["fingerprint"].as_str().unwrap().to_owned();
        let r = client
            .call(apply_tool, json!({"fingerprint": print, "confirm": true}))
            .await;
        assert!(is_error(&r), "{apply_tool}: {r}");
        let result = body(&r);
        assert_eq!(result["applied"], false);
        assert!(result["error"].as_str().unwrap().contains("conflict"));
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn cloud_sync_pull_plan_changes_nothing_and_apply_downloads() {
    let cloud = seeded_cloud(&[("b.png", b"bbbb", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/local-only.txt", "mine");
    let before = snapshot(&cloud, &root, &backups);

    let r = client.call("cloud_sync_pull_plan", json!({})).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert!(
        plan["plan"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["path"] == "b.png" && s["action"] == "download"),
        "{plan}"
    );
    assert!(!root.path().join("src/b.png").exists());
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(read(&root, "src/b.png"), "bbbb");
    // Never deletes local files.
    assert_eq!(read(&root, "src/local-only.txt"), "mine");
}

#[tokio::test]
async fn cloud_sync_pull_apply_is_refused_without_confirmation_or_after_changes() {
    let cloud = seeded_cloud(&[("b.png", b"bbbb", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    let print = plan_print(&mut client, "cloud_sync_pull_plan", json!({})).await;
    let before = snapshot(&cloud, &root, &backups);
    for call in [
        json!({"fingerprint": print}),
        json!({"fingerprint": print, "confirm": false}),
        json!({"confirm": true}),
        json!({"fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("cloud_sync_pull_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // Another cloud file appears after the plan.
    add_cloud_file(&cloud, "c.png", b"cc", "Game");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(is_error(&r), "{r}");
    assert!(!root.path().join("src/b.png").exists());
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn cloud_change_tools_refuse_paths_outside_the_root() {
    let cloud = seeded_cloud(&[]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/a.png", "aaa");
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("a.png"), "aaa").unwrap();
    std::fs::write(
        outside.path().join("ttskit.toml"),
        "[cloud]\nfolder = \"Game\"\n\n[local]\ndir = \"src\"\n",
    )
    .unwrap();
    let outside_file = outside.path().join("a.png").to_str().unwrap().to_owned();
    let outside_config = outside
        .path()
        .join("ttskit.toml")
        .to_str()
        .unwrap()
        .to_owned();
    let before = snapshot(&cloud, &root, &backups);

    let mut cases: Vec<(&str, Value)> = Vec::new();
    for file in ["../a.png", outside_file.as_str()] {
        cases.push(("cloud_upload_plan", json!({"file": file})));
        cases.push(("cloud_upload_apply", json!({"file": file})));
    }
    for config in ["../ttskit.toml", outside_config.as_str()] {
        cases.push((
            "cloud_upload_plan",
            json!({"file": "src/a.png", "config": config}),
        ));
        cases.push((
            "cloud_upload_apply",
            json!({"file": "src/a.png", "config": config}),
        ));
        for tool in [
            "cloud_sync_push_plan",
            "cloud_sync_push_apply",
            "cloud_sync_pull_plan",
            "cloud_sync_pull_apply",
        ] {
            cases.push((tool, json!({"config": config})));
        }
    }
    for (tool, mut args) in cases {
        if tool.ends_with("apply") {
            args["fingerprint"] = json!("0000000000000000");
            args["confirm"] = json!(true);
        }
        let r = client.call(tool, args.clone()).await;
        let error = error_text(&r);
        assert!(
            error.contains("`..`") || error.contains("outside the project root"),
            "{tool} {args}: {error}"
        );
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn cloud_change_tools_report_a_failing_backend_and_limit_prune_to_sync() {
    let cloud = seeded_cloud(&[]);
    let (mut client, root, _backups) = cloud_project(&cloud).await;
    write(&root, "src/a.png", "aaa");
    // No tool has a prune or backup directory argument.
    let r = client.request("tools/list", json!({})).await;
    let tools = r["result"]["tools"].as_array().unwrap();
    let mut checked = 0;
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        if name.starts_with("cloud_upload")
            || name.starts_with("cloud_delete")
            || name.starts_with("cloud_sync")
        {
            checked += 1;
            let schema = tool["inputSchema"].to_string();
            // Only the sync tools can prune (delete); upload has no such option.
            assert_eq!(
                schema.contains("prune"),
                name.starts_with("cloud_sync"),
                "{name}: {schema}"
            );
            assert!(!schema.contains("backup"), "{name}: {schema}");
            assert!(!schema.contains("yes"), "{name}: {schema}");
        }
    }
    assert_eq!(checked, 8);

    let failing: cloud_tools::BackendFactory = Arc::new(|| Err("Steam is not running".to_owned()));
    let (mut client, root, _backups) = {
        let root = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        let server = McpServer::new(resolve_root(Some(root.path())).unwrap())
            .with_backend(failing)
            .with_backup_dir(backups.path().to_owned());
        let mut client = attach(server).await;
        client.initialize().await;
        write(
            &root,
            "ttskit.toml",
            "[cloud]\nfolder = \"Game\"\n\n[local]\ndir = \"src\"\n",
        );
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        (client, root, backups)
    };
    write(&root, "src/a.png", "aaa");
    for (tool, args) in [
        ("cloud_upload_plan", json!({"file": "src/a.png"})),
        ("cloud_sync_push_plan", json!({})),
        ("cloud_sync_pull_plan", json!({})),
        (
            "cloud_upload_apply",
            json!({"file": "src/a.png", "fingerprint": "00", "confirm": true}),
        ),
        (
            "cloud_sync_push_apply",
            json!({"fingerprint": "00", "confirm": true}),
        ),
        (
            "cloud_sync_pull_apply",
            json!({"fingerprint": "00", "confirm": true}),
        ),
    ] {
        let r = client.call(tool, args).await;
        assert_eq!(error_text(&r), "Steam is not running", "{tool}");
    }
}

#[test]
fn the_backup_directory_comes_from_the_server_setting() {
    let dir = tempfile::tempdir().unwrap();
    let store = cloud_change_tools::backup_store(&Some(dir.path().to_owned())).unwrap();
    assert_eq!(store.root(), dir.path());
}

// ---- Prune ----

/// A local directory for pull tests: files go to `<root>/.trash` instead of
/// the real recycle bin.
struct TestDir(ttskit_cloud::FsDir, PathBuf);

impl ttskit_cloud::LocalDir for TestDir {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        self.0.read(path)
    }
    fn write(&mut self, path: &str, data: &[u8]) -> std::io::Result<()> {
        self.0.write(path, data)
    }
    fn trash(&mut self, path: &str) -> std::io::Result<()> {
        let to = self.1.parent().unwrap().join(".trash").join(path);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::rename(self.1.join(path), to)
    }
}

fn test_local_dir() -> cloud_change_tools::LocalDirFactory {
    Arc::new(|dir| {
        Box::new(TestDir(ttskit_cloud::FsDir::new(dir.clone()), dir))
            as Box<dyn ttskit_cloud::LocalDir>
    })
}

fn key_of(name: &str, data: &[u8]) -> String {
    format!("{}_{name}", ttskit_cloud::sha1_hex(data))
}

/// The cloud has `old.png` ("old") and the cloud-only `gone.png`; locally
/// `old.png` differs and `new.png` is new.
async fn push_prune_project() -> (SharedCloud, Client, tempfile::TempDir, tempfile::TempDir) {
    let cloud = seeded_cloud(&[("old.png", b"old", "Game"), ("gone.png", b"gone", "Game")]);
    let (client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/old.png", "different");
    write(&root, "src/new.png", "fresh");
    (cloud, client, root, backups)
}

#[tokio::test]
async fn push_prune_plan_shows_deletions_and_changes_nothing() {
    let (cloud, mut client, root, backups) = push_prune_project().await;
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call("cloud_sync_push_plan", json!({"prune": true}))
        .await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["plan"]["prune"], true);
    let steps = plan["plan"]["steps"].as_array().unwrap();
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == "gone.png" && s["action"] == "delete"),
        "{plan}"
    );
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == "old.png" && s["action"] == "upload" && s["reason"] == "changed"),
        "{plan}"
    );
    assert!(plan["warning"].as_str().unwrap().contains("DELETES"));
    assert!(plan["next"].as_str().unwrap().contains("DELETES"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn push_prune_apply_replaces_and_deletes_and_backs_up() {
    let (cloud, mut client, root, backups) = push_prune_project().await;
    let args = json!({"prune": true});
    let print = plan_print(&mut client, "cloud_sync_push_plan", args.clone()).await;
    let backups_before = entries_of(&backups);
    let r = client
        .call(
            "cloud_sync_push_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["plan"]["prune"], true);
    let names = cloud.names();
    assert!(!names.contains(&key_of("gone.png", b"gone")), "{names:?}");
    assert!(!names.contains(&key_of("old.png", b"old")), "{names:?}");
    assert_eq!(
        cloud
            .with(|c| c.contents(&key_of("old.png", b"different")))
            .unwrap(),
        b"different"
    );
    assert!(names.contains(&key_of("new.png", b"fresh")));
    assert!(entries_of(&backups) > backups_before);
    let manifest = read(&root, "ttskit.manifest.json");
    assert!(manifest.contains("new.png") && manifest.contains("old.png"));
}

#[tokio::test]
async fn push_without_prune_on_the_same_state_deletes_nothing() {
    let (cloud, mut client, _root, _backups) = push_prune_project().await;
    let print = plan_print(&mut client, "cloud_sync_push_plan", json!({})).await;
    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let names = cloud.names();
    assert!(names.contains(&key_of("gone.png", b"gone")));
    assert!(names.contains(&key_of("old.png", b"old")));
    assert!(names.contains(&key_of("new.png", b"fresh")));
}

#[tokio::test]
async fn push_a_plan_cannot_be_applied_with_another_prune_value() {
    let (cloud, mut client, root, backups) = push_prune_project().await;
    let plain = plan_print(&mut client, "cloud_sync_push_plan", json!({})).await;
    let pruning = plan_print(&mut client, "cloud_sync_push_plan", json!({"prune": true})).await;
    assert_ne!(plain, pruning);
    let before = snapshot(&cloud, &root, &backups);

    // Without prune, applied with prune.
    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"prune": true, "fingerprint": plain, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(body(&r)["plan"]["plan"]["prune"], true);
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(pruning));
    // With prune, applied without it.
    let r = client
        .call(
            "cloud_sync_push_apply",
            json!({"fingerprint": pruning, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(body(&r)["plan"]["plan"]["prune"], false);
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(plain));
    // Explicit false is the same as omitted.
    let r = client
        .call("cloud_sync_push_plan", json!({"prune": false}))
        .await;
    assert_eq!(body(&r)["fingerprint"], json!(plain));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn push_prune_apply_is_refused_without_confirmation_or_after_changes() {
    let (cloud, mut client, root, backups) = push_prune_project().await;
    let args = json!({"prune": true});
    let print = plan_print(&mut client, "cloud_sync_push_plan", args.clone()).await;
    let before = snapshot(&cloud, &root, &backups);
    for call in [
        json!({"prune": true, "fingerprint": print}),
        json!({"prune": true, "fingerprint": print, "confirm": false}),
        json!({"prune": true, "confirm": true}),
        json!({"prune": true, "fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("cloud_sync_push_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // Another client adds a cloud file after the plan.
    add_cloud_file(&cloud, "extra.png", b"x", "Game");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_sync_push_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn pull_prune_recycles_local_only_files_only_when_asked() {
    let cloud = seeded_cloud(&[("b.png", b"bbbb", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/local-only.txt", "mine");
    let before = snapshot(&cloud, &root, &backups);

    let r = client
        .call("cloud_sync_pull_plan", json!({"prune": true}))
        .await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert!(
        plan["plan"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["path"] == "local-only.txt" && s["action"] == "delete"),
        "{plan}"
    );
    assert!(plan["warning"].as_str().unwrap().contains("recycle bin"));
    assert!(plan["next"].as_str().unwrap().contains("recycle bin"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    let pruning = plan["fingerprint"].as_str().unwrap().to_owned();
    let plain = plan_print(&mut client, "cloud_sync_pull_plan", json!({})).await;
    assert_ne!(plain, pruning);

    // Cross-prune applies are refused with the fresh plan, nothing changes.
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"prune": true, "fingerprint": plain, "confirm": true}),
        )
        .await;
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(pruning));
    assert!(is_error(&r));
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"fingerprint": pruning, "confirm": true}),
        )
        .await;
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(plain));
    assert!(is_error(&r));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // Missing confirmation or a wrong fingerprint, prune set.
    for call in [
        json!({"prune": true, "fingerprint": pruning}),
        json!({"prune": true, "fingerprint": pruning, "confirm": false}),
        json!({"prune": true, "fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("cloud_sync_pull_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // Without prune the local-only file stays.
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"fingerprint": plain, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(read(&root, "src/local-only.txt"), "mine");
    assert_eq!(read(&root, "src/b.png"), "bbbb");

    // With prune it goes to the (test) recycle bin.
    let print = plan_print(&mut client, "cloud_sync_pull_plan", json!({"prune": true})).await;
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"prune": true, "fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert_eq!(body(&r)["applied"], true);
    assert!(!root.path().join("src/local-only.txt").exists());
    assert_eq!(read(&root, ".trash/local-only.txt"), "mine");
    assert_eq!(read(&root, "src/b.png"), "bbbb");
}

#[tokio::test]
async fn pull_prune_apply_is_refused_after_the_cloud_changed() {
    let cloud = seeded_cloud(&[("b.png", b"bbbb", "Game")]);
    let (mut client, root, backups) = cloud_project(&cloud).await;
    write(&root, "src/local-only.txt", "mine");
    let print = plan_print(&mut client, "cloud_sync_pull_plan", json!({"prune": true})).await;
    add_cloud_file(&cloud, "c.png", b"cc", "Game");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_sync_pull_apply",
            json!({"prune": true, "fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    assert!(!root.path().join(".trash").exists());
}

// ---- Cloud delete ----

async fn delete_project() -> (SharedCloud, Client, tempfile::TempDir, tempfile::TempDir) {
    let cloud = seeded_cloud(&[("keep.png", b"keep", "Game"), ("gone.png", b"gone", "Game")]);
    let (client, root, backups) = cloud_project(&cloud).await;
    (cloud, client, root, backups)
}

/// The cloud names of the index entries.
fn indexed_names(cloud: &SharedCloud) -> Vec<String> {
    let index = ttskit_cloud::CloudIndex::load(cloud).unwrap();
    index.entries.iter().map(|e| e.name.clone()).collect()
}

#[tokio::test]
async fn cloud_delete_plan_changes_nothing_and_apply_deletes() {
    let (cloud, mut client, root, backups) = delete_project().await;
    let before = snapshot(&cloud, &root, &backups);
    let args = json!({"name": "Game/gone.png"});

    let r = client.call("cloud_delete_plan", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["target"], "file");
    assert_eq!(plan["files"][0]["name"], "gone.png");
    assert_eq!(plan["dry_run"], true);
    let warning = plan["warning"].as_str().unwrap();
    assert!(warning.contains("cannot be undone") && warning.contains("not the content"));
    assert!(plan["next"].as_str().unwrap().contains("cannot be undone"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
    let print = plan["fingerprint"].as_str().unwrap().to_owned();

    let r = client
        .call(
            "cloud_delete_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["done"], true);
    assert!(result["backup"].is_string());
    let names = cloud.names();
    assert!(!names.contains(&key_of("gone.png", b"gone")), "{names:?}");
    assert!(names.contains(&key_of("keep.png", b"keep")));
    assert_eq!(indexed_names(&cloud), ["keep.png"]);
    assert!(entries_of(&backups) > before.backups);
}

#[tokio::test]
async fn cloud_delete_of_a_folder_removes_everything_below_it() {
    let (cloud, mut client, _root, backups) = delete_project().await;
    let args = json!({"folder": "Game"});
    let r = client.call("cloud_delete_plan", args.clone()).await;
    assert!(!is_error(&r), "{r}");
    let plan = body(&r);
    assert_eq!(plan["target"], "folder");
    assert_eq!(plan["files"].as_array().unwrap().len(), 2);
    let print = plan["fingerprint"].as_str().unwrap().to_owned();
    assert_eq!(entries_of(&backups), 0);
    let r = client
        .call(
            "cloud_delete_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(indexed_names(&cloud).is_empty());
    assert!(!cloud.names().iter().any(|n| n.ends_with(".png")));
    assert!(entries_of(&backups) > 0);
}

#[tokio::test]
async fn cloud_delete_apply_is_refused_without_confirmation_or_after_changes() {
    let (cloud, mut client, root, backups) = delete_project().await;
    let args = json!({"folder": "Game"});
    let print = plan_print(&mut client, "cloud_delete_plan", args.clone()).await;
    let before = snapshot(&cloud, &root, &backups);

    let mut no_confirm = args.clone();
    no_confirm["fingerprint"] = json!(print);
    let mut no_print = args.clone();
    no_print["confirm"] = json!(true);
    for call in [
        no_confirm,
        no_print,
        with_confirmation(args.clone(), &print, json!(false)),
        with_confirmation(args.clone(), "0000000000000000", json!(true)),
        with_confirmation(args.clone(), "", json!(true)),
    ] {
        let r = client.call("cloud_delete_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // A file is added to the folder after the plan.
    add_cloud_file(&cloud, "extra.png", b"x", "Game");
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_delete_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(body(&r)["plan"]["files"].as_array().unwrap().len(), 3);
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    // The planned file changes after the plan: it disappears from the cloud.
    let args = json!({"name": "Game/gone.png"});
    let print = plan_print(&mut client, "cloud_delete_plan", args.clone()).await;
    let key = key_of("gone.png", b"gone");
    cloud.with(|c| ttskit_cloud::CloudBackend::delete(c, &key).unwrap());
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call(
            "cloud_delete_apply",
            with_confirmation(args, &print, json!(true)),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));
}

#[tokio::test]
async fn cloud_delete_rejects_bad_targets_and_a_failing_backend() {
    let (cloud, mut client, root, backups) = delete_project().await;
    let before = snapshot(&cloud, &root, &backups);
    let r = client
        .call("cloud_delete_plan", json!({"name": "Game/missing.png"}))
        .await;
    assert!(is_error(&r), "{r}");
    for args in [json!({}), json!({"name": "a.png", "folder": "Game"})] {
        let r = client.call("cloud_delete_plan", args.clone()).await;
        assert!(error_text(&r).contains("exactly one"), "{args}");
        let mut apply = args;
        apply["fingerprint"] = json!("00");
        apply["confirm"] = json!(true);
        let r = client.call("cloud_delete_apply", apply).await;
        assert!(is_error(&r));
    }
    let r = client
        .call(
            "cloud_delete_apply",
            json!({"name": "Game/missing.png", "fingerprint": "00", "confirm": true}),
        )
        .await;
    assert!(is_error(&r));
    assert_unchanged(&before, &snapshot(&cloud, &root, &backups));

    let failing: cloud_tools::BackendFactory = Arc::new(|| Err("Steam is not running".to_owned()));
    let root = tempfile::tempdir().unwrap();
    let server = McpServer::new(resolve_root(Some(root.path())).unwrap())
        .with_backend(failing)
        .with_backup_dir(root.path().join("backups"));
    let mut client = attach(server).await;
    client.initialize().await;
    for (tool, args) in [
        ("cloud_delete_plan", json!({"name": "a.png"})),
        (
            "cloud_delete_apply",
            json!({"name": "a.png", "fingerprint": "00", "confirm": true}),
        ),
    ] {
        let r = client.call(tool, args).await;
        assert_eq!(error_text(&r), "Steam is not running", "{tool}");
    }
}

// Image build prune: only with image support.

#[cfg(feature = "image")]
#[tokio::test]
async fn image_build_prune_deletes_stale_outputs_only_when_asked() {
    let (mut client, root) = image_project().await;
    // Build both boards, then drop one source: its output is stale.
    let print = plan_print(&mut client, "image_build_plan", json!({})).await;
    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    std::fs::remove_file(root.path().join("art/boards/b.png")).unwrap();
    let stale_output = root.path().join("assets/Boards/b.png");
    assert!(stale_output.exists());

    let r = client
        .call("image_build_plan", json!({"prune": true}))
        .await;
    assert!(!is_error(&r), "{r}");
    let pruning_plan = body(&r);
    let stale = pruning_plan["plan"]["stale"].as_array().unwrap();
    assert_eq!(stale.len(), 1, "{pruning_plan}");
    assert!(stale[0]["path"].as_str().unwrap().ends_with("b.png"));
    assert!(
        pruning_plan["warning"]
            .as_str()
            .unwrap()
            .contains("DELETES")
    );
    assert!(pruning_plan["next"].as_str().unwrap().contains("DELETES"));
    assert!(stale_output.exists());
    let pruning = pruning_plan["fingerprint"].as_str().unwrap().to_owned();
    let plain = plan_print(&mut client, "image_build_plan", json!({})).await;
    assert_ne!(plain, pruning);

    // Cross-prune applies are refused with the fresh plan; nothing is deleted.
    let r = client
        .call(
            "image_build_apply",
            json!({"prune": true, "fingerprint": plain, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(pruning));
    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": pruning, "confirm": true}),
        )
        .await;
    assert!(error_text(&r).contains("state changed"));
    assert_eq!(body(&r)["plan"]["fingerprint"], json!(plain));
    for call in [
        json!({"prune": true, "fingerprint": pruning}),
        json!({"prune": true, "fingerprint": pruning, "confirm": false}),
        json!({"prune": true, "fingerprint": "0000000000000000", "confirm": true}),
    ] {
        let r = client.call("image_build_apply", call.clone()).await;
        assert!(is_error(&r), "{call}");
    }
    assert!(stale_output.exists());

    // Without prune the stale output stays.
    let r = client
        .call(
            "image_build_apply",
            json!({"fingerprint": plain, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    assert!(stale_output.exists());

    // With prune it is deleted, and the result carries the prune report.
    let print = plan_print(&mut client, "image_build_plan", json!({"prune": true})).await;
    let r = client
        .call(
            "image_build_apply",
            json!({"prune": true, "fingerprint": print, "confirm": true}),
        )
        .await;
    assert!(!is_error(&r), "{r}");
    let result = body(&r);
    assert_eq!(result["applied"], true);
    assert_eq!(result["ok"], true);
    assert!(result["prune"].is_object(), "{result}");
    assert!(!stale_output.exists());
    assert!(root.path().join("assets/Boards/a.png").exists());
}

#[cfg(feature = "image")]
#[tokio::test]
async fn image_build_tools_offer_prune() {
    let (mut client, _root) = local(None).await;
    let r = client.request("tools/list", json!({})).await;
    for tool in r["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        if name.starts_with("image_build") {
            assert!(tool["inputSchema"].to_string().contains("prune"), "{name}");
        }
    }
}

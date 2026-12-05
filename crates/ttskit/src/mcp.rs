//! `ttskit mcp`: a Model Context Protocol server on stdio that exposes
//! ttskit's save, image and Steam Cloud commands to AI assistants
//! (unofficial, not affiliated with Berserk Games).
//!
//! Stdout carries only the protocol. Every path a tool reads or writes must
//! be inside the server's root.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::transport::IntoTransport;
use rmcp::{RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde_json::{Value, json};

use self::change_tools::{
    ImageBuildApplyArgs, ImageBuildArgs, RewriteUrlsApplyArgs, RewriteUrlsArgs,
};
use self::cloud_change_tools::{
    CloudDeleteApplyArgs, CloudDeleteArgs, CloudSyncApplyArgs, CloudSyncArgs, CloudUploadApplyArgs,
    CloudUploadArgs,
};
use self::cloud_tools::{CloudListArgs, CloudStatusArgs};
use self::image_tools::ImageCheckArgs;
use self::save_tools::{
    ManifestShowArgs, SaveCheckUrlsArgs, SaveDiffArgs, SaveLintArgs, SaveScanArgs,
};

const INSTRUCTIONS: &str = "Unofficial ttskit tools for Tabletop Simulator mod files \
(not affiliated with Berserk Games). The save_scan, save_lint, save_diff, save_check_urls and \
manifest_show tools are read-only and work on files inside the server's root \
(only save_check_urls uses the network); their results are the JSON of the matching ttskit \
commands. The cloud tools (only in builds with Steam support) open Steam for each call, so Steam must be running and logged in; if it is not, they fail with the reason. cloud_list and cloud_status are read-only; cloud_upload, cloud_delete, cloud_sync_push and cloud_sync_pull are plan and apply pairs. cloud_delete deletes a cloud file or folder for good (the index backup does not hold file contents). Sync push and pull only add files unless prune: true is given (then push replaces and deletes cloud files and pull recycles local files); the plan shows exactly what happens, and the apply must be given the same prune as the plan. image_check (only in builds with image support) is local and read-only too. Tools that change files come in pairs: save_rewrite_urls_plan and image_build_plan (only with image support) change nothing and return a fingerprint; the matching *_apply tool needs the same arguments, that fingerprint and confirm: true, and refuses if anything changed since the plan. Deleting (cloud_delete, and prune: true on image_build and the cloud syncs) happens only in an apply with the same arguments as its plan, which lists what is deleted.";

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("a JSON value serializes")
}

fn success(value: &Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(pretty(value))])
}

fn failure(value: &Value) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(pretty(value))])
}

/// Resolve `--root` to an absolute path; it must be an existing directory.
fn resolve_root(root: Option<&Path>) -> Result<PathBuf, String> {
    let root = root.unwrap_or_else(|| Path::new("."));
    let canonical = std::fs::canonicalize(root)
        .map_err(|e| format!("cannot use root {}: {e}", root.display()))?;
    if !canonical.is_dir() {
        return Err(format!("root {} is not a directory", root.display()));
    }
    Ok(strip_verbatim(canonical))
}

/// Windows canonical paths look like `\\?\C:\dir`; the plain form is what a
/// person (or an assistant) expects to see.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

#[derive(Clone)]
struct McpServer {
    root: PathBuf,
    /// Makes the HTTP client of `save_check_urls`.
    fetcher: save_tools::FetcherFactory,
    /// Opens the cloud backend per tool call; `None` in builds without Steam
    /// support, which then do not list the cloud tools.
    backend: Option<cloud_tools::BackendFactory>,
    /// Where the cloud index backups go; `None`: `TTSKIT_BACKUP_DIR`, else the
    /// CLI's default. Not an argument of any tool.
    backup_dir: Option<PathBuf>,
    /// Makes the local directory a pull writes to (tests replace it so that
    /// pruned files do not go to the real recycle bin).
    local_dir: cloud_change_tools::LocalDirFactory,
    /// Serializes all use of the cloud backend, held across a whole call.
    cloud_lock: Arc<tokio::sync::Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

impl McpServer {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            fetcher: save_tools::http_fetcher(),
            backend: cloud_tools::production_backend(),
            backup_dir: None,
            local_dir: cloud_change_tools::fs_dir(),
            cloud_lock: Arc::default(),
            tool_router: Self::router(cloud_tools::production_backend().is_some()),
        }
    }

    /// Use another local directory implementation for pulls (tests).
    #[cfg(test)]
    fn with_local_dir(mut self, factory: cloud_change_tools::LocalDirFactory) -> Self {
        self.local_dir = factory;
        self
    }

    /// Keep the index backups in `dir` (tests).
    #[cfg(test)]
    fn with_backup_dir(mut self, dir: PathBuf) -> Self {
        self.backup_dir = Some(dir);
        self
    }

    /// All tools of this build: the cloud tools need a backend factory, the
    /// image tool needs the `image` feature; without them they are not listed.
    fn router(cloud: bool) -> ToolRouter<Self> {
        let router = cloud_tools::with_cloud_tools(Self::tool_router(), cloud);
        image_tools::with_image_tools(router, image_tools::available())
    }

    /// Use another cloud backend factory (tests); this lists the cloud tools.
    #[cfg(test)]
    fn with_backend(mut self, backend: cloud_tools::BackendFactory) -> Self {
        self.backend = Some(backend);
        self.tool_router = Self::router(true);
        self
    }

    /// Run `work` with the backend factory on a blocking thread, holding the
    /// cloud lock for the whole call. `work` opens the backend itself (so it
    /// can validate its arguments before connecting) and must do all its
    /// backend work inside, since the Steam backend is not `Send`. Failures
    /// are normal tool errors.
    async fn with_cloud<F>(&self, work: F) -> CallToolResult
    where
        F: FnOnce(&cloud_tools::BackendFactory) -> Result<Value, String> + Send + 'static,
    {
        self.with_cloud_value(move |factory| work(factory).map_err(plan_apply::error))
            .await
    }

    /// Like [`Self::with_cloud`], for work whose error is a whole result body
    /// (the plan/apply tools).
    async fn with_cloud_value<F>(&self, work: F) -> CallToolResult
    where
        F: FnOnce(&cloud_tools::BackendFactory) -> Result<Value, Value> + Send + 'static,
    {
        let Some(factory) = self.backend.clone() else {
            return failure(&json!({ "error": "this build has no Steam support" }));
        };
        let guard = self.cloud_lock.clone().lock_owned().await;
        change_tools::run(move || {
            let _guard = guard;
            work(&factory)
        })
        .await
    }

    /// Use another HTTP client factory for `save_check_urls` (tests).
    #[cfg(test)]
    fn with_fetcher(mut self, fetcher: save_tools::FetcherFactory) -> Self {
        self.fetcher = fetcher;
        self
    }
}

/// Resolve a path the assistant gave: it must stay inside `root` (a canonical
/// path), also through symlinks, and must exist.
fn resolve_in_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(format!(
            "path {} contains `..`; use a path inside the project root {}",
            path.display(),
            root.display()
        ));
    }
    let joined = root.join(path); // an absolute path replaces the root
    let canonical = std::fs::canonicalize(&joined)
        .map(strip_verbatim)
        .map_err(|e| format!("cannot use path {}: {e}", joined.display()))?;
    if !canonical.starts_with(root) {
        return Err(format!(
            "path {} is outside the project root {}; start `ttskit mcp --root DIR` to allow it",
            path.display(),
            root.display()
        ));
    }
    Ok(canonical)
}

/// Resolve a path to write: the file need not exist, but its directory must,
/// and it must be inside `root` (also through symlinks, for the directory and
/// for an existing file). The file name must be a plain name.
fn resolve_output_in_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let name = match path.components().next_back() {
        Some(Component::Normal(name)) => name.to_owned(),
        _ => {
            return Err(format!(
                "path {} must name a file inside the project root {}",
                path.display(),
                root.display()
            ));
        }
    };
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    // Checks `..`, existence of the directory and containment.
    let dir = resolve_in_root(root, parent)?;
    let target = dir.join(name);
    if target.exists() {
        // An existing file (or a symlink to one) must also be inside.
        return resolve_in_root(root, &target);
    }
    Ok(target)
}

#[tool_router]
impl McpServer {
    #[tool(
        description = "List the asset URLs (images, models, audio, ...) of a save file, grouped by host class, with every place that uses them. Local, read-only; the path must be inside the server's root. Same JSON as `ttskit cloud scan --json`."
    )]
    async fn save_scan(&self, Parameters(args): Parameters<SaveScanArgs>) -> CallToolResult {
        let root = self.root.clone();
        save_tools::run(move || save_tools::scan(&root, args)).await
    }

    #[tool(
        description = "Check a save file for common mistakes (duplicate GUIDs, positions out of bounds, ...) with the rules of `ttskit save lint`. Findings are a normal result (see the summary); only an unreadable save, a bad config or an unknown rule id is an error. Local, read-only; paths must be inside the server's root. Without `config`, ttskit.toml in the root is used if it exists."
    )]
    async fn save_lint(&self, Parameters(args): Parameters<SaveLintArgs>) -> CallToolResult {
        let root = self.root.clone();
        save_tools::run(move || save_tools::lint(&root, args)).await
    }

    #[tool(
        description = "Compare two save files semantically and list the objects added, removed and changed (same JSON as `ttskit save diff --json`). Equal saves give an empty change list. Local, read-only; paths must be inside the server's root."
    )]
    async fn save_diff(&self, Parameters(args): Parameters<SaveDiffArgs>) -> CallToolResult {
        let root = self.root.clone();
        save_tools::run(move || save_tools::diff(&root, args)).await
    }

    #[tool(
        description = "Request every asset URL of a save file over the network (HEAD, or ranged GET with verify_content) and report which ones are ok, redirected, dead, unreachable or skipped (same JSON as `ttskit save check-urls --json`). Dead or unreachable URLs are a normal result, not an error. Needs internet access and can take a while; the save path must be inside the server's root."
    )]
    async fn save_check_urls(
        &self,
        Parameters(args): Parameters<SaveCheckUrlsArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        let fetcher = self.fetcher.clone();
        save_tools::run(move || save_tools::check_urls(&root, &fetcher, args)).await
    }

    #[tool(
        description = "Show the asset manifest (ttskit.manifest.json) that maps uploaded files to URLs, as `ttskit cloud manifest --json` does. A missing default manifest gives the empty one. Local, read-only; the path must be inside the server's root."
    )]
    async fn manifest_show(
        &self,
        Parameters(args): Parameters<ManifestShowArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        save_tools::run(move || save_tools::manifest_show(&root, args)).await
    }

    #[tool(
        description = "Step 1 of rewriting asset URLs in a save: show what `ttskit save rewrite-urls` would replace (its dry-run JSON) and return a fingerprint. Changes nothing. Give `map` (old/new URL file), `from_manifest` and/or `normalize_steam_hosts`, and `out` or `in_place` for where the result goes; the result says whether the output exists and would be overwritten. Paths must be inside the server's root. Then call save_rewrite_urls_apply."
    )]
    async fn save_rewrite_urls_plan(
        &self,
        Parameters(args): Parameters<RewriteUrlsArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        change_tools::run(move || change_tools::rewrite_urls_plan(&root, &args)).await
    }

    #[tool(
        description = "Step 2 of rewriting asset URLs: with the same arguments as save_rewrite_urls_plan plus its fingerprint and confirm: true, write the new save (to `out`, overwriting an existing file, or in place). Refused, with nothing written, if confirm is not true, the fingerprint is missing or wrong, the inputs changed since the plan (the result then holds the fresh plan), or there is no `out` or `in_place`."
    )]
    async fn save_rewrite_urls_apply(
        &self,
        Parameters(args): Parameters<RewriteUrlsApplyArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        change_tools::run(move || change_tools::rewrite_urls_apply(&root, &args)).await
    }

    #[tool(
        description = "Step 1 of building images from the project config's [[image.pipeline]] rules: show what `ttskit image build` would build (its dry-run JSON) and return a fingerprint. Changes nothing. Default config: ttskit.toml in the root. With prune: true the plan marks that the apply would also DELETE the output files the pipeline no longer produces (listed as plan.stale). Then call image_build_apply. Only in builds with the `image` feature."
    )]
    async fn image_build_plan(
        &self,
        Parameters(args): Parameters<ImageBuildArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        change_tools::run(move || change_tools::image_build_plan(&root, &args)).await
    }

    #[tool(
        description = "Step 2 of building images: with the same arguments as image_build_plan plus its fingerprint and confirm: true, build the outputs and update the cache file. Pass the same prune value as the plan: with prune: true it also DELETES the outputs the pipeline no longer produces. Refused, with nothing built, if confirm is not true, the fingerprint is missing or wrong, or the plan changed since (the result then holds the fresh plan). If some images fail the result is an error with ok: false; the images that were built stay. Only in builds with the `image` feature."
    )]
    async fn image_build_apply(
        &self,
        Parameters(args): Parameters<ImageBuildApplyArgs>,
    ) -> CallToolResult {
        let root = self.root.clone();
        change_tools::run(move || change_tools::image_build_apply(&root, &args)).await
    }

    #[tool(
        description = "Report images that are larger than the game can use well (same JSON as `ttskit image check --json`): for each image its format, size and findings such as side-too-long, plus an `errors` list of files that could not be read. Findings are a normal result. Local, read-only; inputs (files or directories) must be inside the server's root. Only in builds with the `image` feature."
    )]
    async fn image_check(&self, Parameters(args): Parameters<ImageCheckArgs>) -> CallToolResult {
        let root = self.root.clone();
        save_tools::run(move || image_tools::check(&root, args)).await
    }

    #[tool(
        description = "List the files in the Steam Cloud of the running Steam account, grouped by folder, with sizes and the quota (same JSON as `ttskit cloud list --json`). Read-only. Opens Steam for this call: Steam must be running and logged in, otherwise the call fails with the reason. Optional `folder` limits the listing."
    )]
    async fn cloud_list(&self, Parameters(args): Parameters<CloudListArgs>) -> CallToolResult {
        self.with_cloud(move |factory| cloud_tools::list(factory, args))
            .await
    }

    #[tool(
        description = "Step 1 of uploading a local file to the Steam Cloud: show what `ttskit cloud upload` would do (its dry-run JSON: name, folder, size, whether a cloud file of that name is replaced, index changes) and return a fingerprint. Changes nothing. The file and config must be inside the server's root; the manifest next to the config is updated by the apply. Then call cloud_upload_apply. Opens Steam for this call."
    )]
    async fn cloud_upload_plan(
        &self,
        Parameters(args): Parameters<CloudUploadArgs>,
    ) -> CallToolResult {
        let (root, backup) = (self.root.clone(), self.backup_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::upload_plan(&root, f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 2 of uploading: with the same arguments as cloud_upload_plan plus its fingerprint and confirm: true, upload the file (replacing a cloud file of the same name), back up the cloud index to the CLI's backup directory and update the manifest. Refused, with nothing done, if confirm is not true, the fingerprint is missing or wrong, or the plan changed (the result then holds the fresh plan). Opens Steam for this call."
    )]
    async fn cloud_upload_apply(
        &self,
        Parameters(args): Parameters<CloudUploadApplyArgs>,
    ) -> CallToolResult {
        let (root, backup) = (self.root.clone(), self.backup_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::upload_apply(&root, f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 1 of deleting a file or a folder (with everything below it) from the Steam Cloud, as `ttskit cloud delete` does: give `name` (folder path and name, display name or cloud name) or `folder`. Returns the dry-run JSON (the files and folders that would go) and a fingerprint. Changes nothing. Deleted files cannot be restored: the index backup holds only the index, not file contents. Then call cloud_delete_apply. Opens Steam for this call."
    )]
    async fn cloud_delete_plan(
        &self,
        Parameters(args): Parameters<CloudDeleteArgs>,
    ) -> CallToolResult {
        let backup = self.backup_dir.clone();
        self.with_cloud_value(move |f| cloud_change_tools::delete_plan(f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 2 of deleting from the Steam Cloud: with the same arguments as cloud_delete_plan plus its fingerprint and confirm: true, back up the cloud index to the CLI's backup directory, DELETE the files and remove them from the index. This cannot be undone for the file contents. Refused, with nothing done, if confirm is not true, the fingerprint is missing or wrong, or the files changed since the plan (the result then holds the fresh plan). Opens Steam for this call."
    )]
    async fn cloud_delete_apply(
        &self,
        Parameters(args): Parameters<CloudDeleteApplyArgs>,
    ) -> CallToolResult {
        let backup = self.backup_dir.clone();
        self.with_cloud_value(move |f| cloud_change_tools::delete_apply(f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 1 of `ttskit cloud sync push`: show which local files of the project config would be uploaded to its cloud folder (the dry-run JSON, including conflicts) and return a fingerprint. Changes nothing. With prune: true the plan also shows the cloud files that would be replaced and the cloud files that are not local, which would be DELETED. Config (default ttskit.toml in the root) must be inside the server's root. Then call cloud_sync_push_apply. Opens Steam for this call."
    )]
    async fn cloud_sync_push_plan(
        &self,
        Parameters(args): Parameters<CloudSyncArgs>,
    ) -> CallToolResult {
        let (root, backup) = (self.root.clone(), self.backup_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::push_plan(&root, f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 2 of sync push: with the same arguments as cloud_sync_push_plan plus its fingerprint and confirm: true, upload the new files, back up the cloud index and refresh the manifest. Pass the same prune value as the plan: with prune: true it also replaces changed cloud files and DELETES cloud files that are not local. Refused, with nothing done, if confirm is not true, the fingerprint is missing or wrong, the plan changed (the result then holds the fresh plan) or the plan has conflicts. Opens Steam for this call."
    )]
    async fn cloud_sync_push_apply(
        &self,
        Parameters(args): Parameters<CloudSyncApplyArgs>,
    ) -> CallToolResult {
        let (root, backup) = (self.root.clone(), self.backup_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::push_apply(&root, f, &backup, &args))
            .await
    }

    #[tool(
        description = "Step 1 of `ttskit cloud sync pull`: show which cloud files of the project config's cloud folder would be downloaded into its local directory (the dry-run JSON, including conflicts) and return a fingerprint. Changes nothing. With prune: true the plan also shows the local files that are not in the cloud folder, which would be moved to the recycle bin. Config (default ttskit.toml in the root) and the local directory must be inside the server's root. Then call cloud_sync_pull_apply. Opens Steam for this call."
    )]
    async fn cloud_sync_pull_plan(
        &self,
        Parameters(args): Parameters<CloudSyncArgs>,
    ) -> CallToolResult {
        let (root, local) = (self.root.clone(), self.local_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::pull_plan(&root, f, &local, &args))
            .await
    }

    #[tool(
        description = "Step 2 of sync pull: with the same arguments as cloud_sync_pull_plan plus its fingerprint and confirm: true, download the files into the local directory. Pass the same prune value as the plan: with prune: true it also moves local files that are not in the cloud folder to the recycle bin. Refused, with nothing done, if confirm is not true, the fingerprint is missing or wrong, the plan changed (the result then holds the fresh plan) or the plan has conflicts. Opens Steam for this call."
    )]
    async fn cloud_sync_pull_apply(
        &self,
        Parameters(args): Parameters<CloudSyncApplyArgs>,
    ) -> CallToolResult {
        let (root, local) = (self.root.clone(), self.local_dir.clone());
        self.with_cloud_value(move |f| cloud_change_tools::pull_apply(&root, f, &local, &args))
            .await
    }

    #[tool(
        description = "Compare a local directory with a Steam Cloud folder (same JSON as `ttskit cloud status --json`): which files are in sync, changed, only local or only in the cloud. Not being in sync is a normal result, see the JSON. Read-only. The directory and config must be inside the server's root; ignore patterns come from the project config (default ttskit.toml in the root). Opens Steam for this call; it fails with the reason if Steam is unavailable."
    )]
    async fn cloud_status(&self, Parameters(args): Parameters<CloudStatusArgs>) -> CallToolResult {
        let root = self.root.clone();
        self.with_cloud(move |factory| cloud_tools::status(&root, factory, args))
            .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(rmcp::model::Implementation::new(
                "ttskit",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start async runtime: {e}"))
}

/// Serve the tools on `transport` until the client disconnects.
async fn serve_on<T, E, A>(server: McpServer, transport: T) -> Result<(), String>
where
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let running = server
        .serve(transport)
        .await
        .map_err(|e| format!("cannot start the MCP server: {e}"))?;
    running
        .waiting()
        .await
        .map_err(|e| format!("the MCP server stopped abnormally: {e}"))?;
    Ok(())
}

/// `ttskit mcp`: serve on stdin and stdout until stdin closes.
pub fn run(root: Option<&Path>) -> Result<(), String> {
    let root = resolve_root(root)?;
    runtime()?.block_on(serve_on(McpServer::new(root), rmcp::transport::stdio()))
}

#[cfg(test)]
mod tests;

mod change_tools;
mod cloud_change_tools;
mod cloud_tools;
mod image_tools;
mod plan_apply;
mod save_tools;

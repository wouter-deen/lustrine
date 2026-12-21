//! Typesetting for trusted scratch source only. The temporary project and disabled shell
//! escape are not a sandbox: LuaLaTeX can still access files as the current user.

mod compat;
mod live;
pub(crate) use live::{LiveEvent, LiveFragment, LivePage, LocateQuery, Located, Source, run_live};

use crate::latex_project::Bundle;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

pub(crate) const MAX_SOURCE_BYTES: usize = 256 * 1024;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_FRAMES: usize = 128;
pub(crate) const EXPECTED_VERSION: &[u8] = b"rtex 0.0.9";
const VERSION_TIMEOUT: Duration = Duration::from_secs(3);
const PASS_TIMEOUT_MS: &str = "20000";
const COMPILE_TIMEOUT_MS: &str = "5000";
const SESSION_TIMEOUT: Duration = Duration::from_secs(35);
// Leave time for the process-group kill within GPUI's 200 ms application quit budget.
const STOP_TIMEOUT: Duration = Duration::from_millis(70);
const CONFIG_HINT: &str = "See docs/development.md for rtex 0.0.9 and LuaLaTeX setup.";
// rtex 0.0.9 assumes one-inch LuaTeX PDF origins even when its exact flag is true.
// Prefix a shipout check on the first source line to preserve diagnostic line numbers.
const PAGE_ORIGIN_GUARD: &str = concat!(
    r"\AddToHook{shipout/before}{",
    r"\ifdim\pdfvariable horigin=1in\else\PackageError{lustrine}{Nonstandard PDF page origin is not supported}{}\fi",
    r"\ifdim\pdfvariable vorigin=1in\else\PackageError{lustrine}{Nonstandard PDF page origin is not supported}{}\fi}",
);

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Layout {
    pub(crate) first_page: Value,
    pub(crate) pages_total: usize,
    pub(crate) wall_ms: u64,
}

/// Must be polled on a Tokio runtime with I/O and time enabled, off the UI thread.
/// Each call creates a new rtex session. Call only with source the user trusts.
#[cfg(test)]
pub(crate) async fn typeset(source: String) -> Result<Layout, String> {
    let project = TempProject::prepare(&source)?;
    let (mut child, group) = project.start().await?;
    let mut pending = PendingLayout::default();
    let mut reader = BufReader::new(child.stdout.take().expect("rtex stdout is piped"));
    let result = timeout(SESSION_TIMEOUT, pending.read(&mut reader)).await;
    drop(reader);
    let result = result.unwrap_or_else(|_| {
        Err(format!(
            "rtex did not produce a converged layout within {} seconds.",
            SESSION_TIMEOUT.as_secs()
        ))
    });
    let stopped = stop(&mut child, group).await;
    match (result, stopped) {
        (Ok(layout), stopped) => stopped.map(|()| layout),
        (Err(error), Ok(())) => Err(pending.with_diagnostics(error)),
        (Err(error), Err(shutdown)) => {
            Err(format!("{}\n{shutdown}", pending.with_diagnostics(error)))
        }
    }
}

/// Some exact lists still contain operations our renderer cannot interpret. Ask the pinned
/// engine for a converged PDF of the same snapshot only when it didn't attach one to the layout.
pub(crate) async fn fallback_pdf(
    source: &str,
    bundle: Option<&Bundle>,
) -> Result<std::sync::Arc<[u8]>, String> {
    let prefix = bundle.map_or("", Bundle::graphics_preamble);
    let project = TempProject::prepare_guarded(guarded_source(source, prefix)?, bundle)?;
    if let Some(bundle) = bundle {
        bundle.prepare_graphics(&project.project).await?;
    }
    check_version(project.config.command(&project.root, &project.project)).await?;
    let output = project.root.join("preview.pdf");
    let mut command = project.config.command(&project.root, &project.project);
    command
        .arg("export")
        .arg("--project")
        .arg(&project.project)
        .arg(format!("--main={}", project.main))
        .arg("--out")
        .arg(&output);
    let (mut child, group) = spawn(&mut command)?;
    let mut reader = BufReader::new(child.stdout.take().expect("rtex stdout is piped"));
    let result: Result<(), String> = timeout(SESSION_TIMEOUT, async {
        let mut line = Vec::new();
        let got_line = read_frame(&mut reader, &mut line, 4096).await?;
        let status = child
            .wait()
            .await
            .map_err(|e| format!("Waiting for rtex PDF fallback: {e}"))?;
        if !got_line || !line.starts_with(b"export: status Ok converged true ") || !status.success()
        {
            return Err(
                "rtex could not produce a converged PDF fallback for this revision.".into(),
            );
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err("Timed out waiting for rtex PDF fallback.".into()));
    drop(reader);
    stop(&mut child, group).await?;
    result?;
    live::snapshot_pdf(&project.root, &project.project, &output)
}

fn guarded_source(source: &str, graphics_preamble: &str) -> Result<String, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "TeX source exceeds the {MAX_SOURCE_BYTES}-byte limit."
        ));
    }
    Ok([
        PAGE_ORIGIN_GUARD,
        graphics_preamble,
        source.strip_prefix('\u{feff}').unwrap_or(source),
    ]
    .concat())
}

struct TempProject {
    config: Config,
    _temp: tempfile::TempDir,
    root: PathBuf,
    project: PathBuf,
    main: String,
}

impl TempProject {
    #[cfg(test)]
    fn prepare(source: &str) -> Result<Self, String> {
        Self::prepare_guarded(guarded_source(source, "")?, None)
    }

    fn prepare_guarded(source: String, bundle: Option<&Bundle>) -> Result<Self, String> {
        let config = Config::load()?;
        let temp = tempfile::Builder::new()
            .prefix("lustrine-")
            .tempdir()
            .map_err(|e| format!("Cannot create a temporary TeX project: {e}"))?;
        let root = temp
            .path()
            .canonicalize()
            .map_err(|e| format!("Cannot resolve the temporary TeX project: {e}"))?;
        let project = root.join("project");
        for dir in [
            &project,
            &root.join("tmp"),
            &root.join("texmf-var"),
            &root.join("texmf-cache"),
        ] {
            fs::create_dir(dir)
                .map_err(|e| format!("Cannot prepare the temporary TeX project: {e}"))?;
        }
        let main = if let Some(bundle) = bundle {
            bundle
                .stage(&project, &source)
                .map_err(|error| format!("Cannot stage the imported LaTeX project: {error}"))?;
            bundle.main().to_owned()
        } else {
            fs::write(project.join("main.tex"), source)
                .map_err(|e| format!("Cannot write temporary main.tex: {e}"))?;
            "main.tex".into()
        };
        Ok(Self {
            config,
            _temp: temp,
            root,
            project,
            main,
        })
    }

    #[cfg(test)]
    async fn start(&self) -> Result<(Child, ProcessGroup), String> {
        self.start_with_support(None).await
    }

    async fn start_with_support(
        &self,
        support: Option<&Path>,
    ) -> Result<(Child, ProcessGroup), String> {
        check_version(self.config.command(&self.root, &self.project)).await?;
        let mut command = self.config.command(&self.root, &self.project);
        if let Some(support) = support {
            command.env("RTEX_TEXDIR", support);
        }
        // Opening the session already schedules the initial background pass.
        command
            .arg("serve")
            .arg("--project")
            .arg(&self.project)
            .arg(format!("--main={}", self.main))
            .arg("--build")
            .arg(self.root.join("build"))
            .args([
                "--pass-timeout-ms",
                PASS_TIMEOUT_MS,
                "--compile-timeout-ms",
                COMPILE_TIMEOUT_MS,
                "--no-picture-cache",
            ])
            .stdin(Stdio::piped());
        spawn(&mut command)
    }
}

struct Config {
    executable: PathBuf,
    vars: Vec<(&'static str, OsString)>,
}

impl Config {
    fn load() -> Result<Self, String> {
        let cwd =
            env::current_dir().map_err(|e| format!("Cannot resolve working directory: {e}"))?;
        let path: Vec<_> = env::var_os("PATH")
            .iter()
            .flat_map(env::split_paths)
            .map(|dir| cwd.join(dir))
            .collect();
        let app_exe = env::current_exe().ok();
        let executable = find_rtex(
            env::var_os("LUSTRINE_RTEX").map(PathBuf::from),
            app_exe.as_deref(),
            Path::new(env!("CARGO_MANIFEST_DIR")),
            &path,
        )?;
        let mut vars = Vec::new();
        if !path.is_empty() {
            let value =
                env::join_paths(&path).map_err(|e| format!("Invalid PATH for rtex: {e}"))?;
            vars.push(("PATH", value));
        }
        for name in ["HOME", "TEXMFHOME", "TEXMFCNF", "TEXINPUTS", "LUAINPUTS"] {
            if let Some(value) = env::var_os(name) {
                vars.push((name, value));
            }
        }
        if let Some(value) = env::var_os("RTEX_TEXDIR") {
            vars.push(("RTEX_TEXDIR", cwd.join(value).into_os_string()));
        }
        if let Some(value) = env::var_os("RTEX_TEXLIVE_BIN") {
            vars.push(("RTEX_TEXLIVE_BIN", cwd.join(value).into_os_string()));
        } else {
            #[cfg(target_os = "macos")]
            {
                // GUI launches may not inherit the shell's MacTeX PATH entry.
                let mactex = Path::new("/Library/TeX/texbin");
                if !path.iter().any(|dir| is_executable(&dir.join("lualatex")))
                    && is_executable(&mactex.join("lualatex"))
                {
                    vars.push(("RTEX_TEXLIVE_BIN", mactex.as_os_str().to_owned()));
                }
            }
        }
        Ok(Self { executable, vars })
    }

    fn command(&self, root: &Path, project: &Path) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .current_dir(project)
            .env_clear()
            .envs(self.vars.iter().map(|(key, value)| (*key, value)))
            .env("shell_escape", "f")
            .env("TMPDIR", root.join("tmp"))
            .env("TEXMFVAR", root.join("texmf-var"))
            .env("TEXMFCACHE", reusable_tex_cache(&self.vars, root))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // v0.0.9 reports TeX issues via Diagnostics on stdout. No unbounded stderr buffer.
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }
}

fn reusable_tex_cache(vars: &[(&str, OsString)], root: &Path) -> OsString {
    if env::var_os("LUSTRINE_TEX_CACHE").is_some_and(|value| value == "off") {
        return root.join("texmf-cache").into_os_string();
    }
    let configured = vars
        .iter()
        .find(|(name, _)| *name == "RTEX_TEXLIVE_BIN")
        .map(|(_, value)| PathBuf::from(value));
    let binary = configured.map(|path| path.join("lualatex")).or_else(|| {
        vars.iter()
            .find(|(name, _)| *name == "PATH")
            .and_then(|(_, value)| {
                env::split_paths(value)
                    .map(|dir| dir.join("lualatex"))
                    .find(|path| is_executable(path))
            })
    });
    let Some(binary) = binary.filter(|path| is_executable(path)) else {
        return root.join("texmf-cache").into_os_string();
    };
    use std::hash::{Hash, Hasher};
    let resolved = fs::canonicalize(&binary).unwrap_or(binary);
    let Ok(metadata) = fs::metadata(&resolved) else {
        return root.join("texmf-cache").into_os_string();
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    resolved.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    for (name, value) in vars
        .iter()
        .filter(|(name, _)| matches!(*name, "TEXMFCNF" | "TEXMFHOME" | "RTEX_TEXLIVE_BIN"))
    {
        name.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    let cache = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".lustrine-tools/cache")
        .join(format!("{:016x}", hasher.finish()));
    if secure_cache_dir(&cache).is_ok() {
        cache.into_os_string()
    } else {
        root.join("texmf-cache").into_os_string()
    }
}

pub(crate) fn secure_cache_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let metadata = path.symlink_metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("TeX cache is not private"));
        }
    }
    if !metadata.is_dir() {
        return Err(io::Error::other("TeX cache is not a directory"));
    }
    Ok(())
}

fn find_rtex(
    explicit: Option<PathBuf>,
    app_exe: Option<&Path>,
    checkout: &Path,
    search_path: &[PathBuf],
) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        if !path.is_absolute() {
            return Err("LUSTRINE_RTEX must be an absolute path to rtex 0.0.9.".into());
        }
        if !is_executable(&path) {
            return Err(format!(
                "LUSTRINE_RTEX does not point to an executable: {}",
                path.display()
            ));
        }
        return Ok(path);
    }

    let name = format!("rtex{}", env::consts::EXE_SUFFIX);
    // Anchor development engines to the build checkout, not the current working directory.
    // A copy in .lustrine-tools survives `cargo clean` and custom Cargo target directories.
    let adjacent = app_exe
        .and_then(local_target_dir)
        .map(|target| target.join("realtime-tex/target/release").join(&name));
    [
        checkout.join(".lustrine-tools/rtex/bin").join(&name),
        checkout.join(".lustrine-tools/realtime-tex/target/release").join(&name),
        checkout.join("target/realtime-tex/target/release").join(&name),
    ].into_iter()
        .chain(adjacent)
        .chain(search_path.iter().map(|dir| dir.join(&name)))
        .find(|candidate| is_executable(candidate))
        .ok_or_else(|| "rtex 0.0.9 could not be found. Build it under .lustrine-tools as shown in docs/development.md, or set LUSTRINE_RTEX to an existing absolute executable path.".into())
}

fn local_target_dir(app_exe: &Path) -> Option<&Path> {
    app_exe
        .parent()?
        .ancestors()
        .skip(1)
        .take(4)
        .find(|path| path.ends_with("target"))
}

pub(crate) fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        metadata.is_file()
    })
}

async fn check_version(mut command: Command) -> Result<(), String> {
    let (mut child, group) = spawn(command.arg("--version"))?;
    let mut reader = BufReader::new(child.stdout.take().expect("rtex stdout is piped"));
    let result = timeout(VERSION_TIMEOUT, async {
        let mut line = Vec::new();
        read_frame(&mut reader, &mut line, 128).await?;
        if line.strip_suffix(b"\r").unwrap_or(&line) != EXPECTED_VERSION {
            return Err(format!(
                "Unsupported rtex version (expected rtex 0.0.9, got {:?}). {CONFIG_HINT}",
                String::from_utf8_lossy(&line)
            ));
        }
        if read_frame(&mut reader, &mut line, 128).await? {
            return Err("Unexpected output from rtex --version.".into());
        }
        let status = child
            .wait()
            .await
            .map_err(|e| format!("Waiting for rtex --version: {e}"))?;
        if !status.success() {
            return Err(format!(
                "rtex --version exited with {status}. {CONFIG_HINT}"
            ));
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err("rtex --version timed out.".into()));
    drop(reader);
    if result.is_err() {
        stop(&mut child, group).await?;
    }
    result
}

fn spawn(command: &mut Command) -> Result<(Child, ProcessGroup), String> {
    spawn_grouped(command).map_err(|e| format!("Cannot start rtex: {e}. {CONFIG_HINT}"))
}

pub(crate) fn spawn_grouped(command: &mut Command) -> io::Result<(Child, ProcessGroup)> {
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn()?;
    let group = ProcessGroup {
        #[cfg(unix)]
        id: child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|id| *id > 1),
    };
    Ok((child, group))
}

// v0.0.9's quit ends the CLI but its event-pump thread holds a Session reference, so normal
// exit is not proof that the live and standby TeX children stopped. Clean up the group on Unix.
pub(crate) struct ProcessGroup {
    #[cfg(unix)]
    id: Option<i32>,
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.id {
            unsafe extern "C" {
                fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
            }
            // SAFETY: this is the positive PID of a child spawned into its own group above.
            // A negative PID targets that group, not Lustrine's group. ESRCH is expected if gone.
            unsafe { kill(-id, 9) };
        }
    }
}

async fn stop(child: &mut Child, group: ProcessGroup) -> Result<(), String> {
    let gracefully = timeout(STOP_TIMEOUT, async {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"{\"cmd\":\"quit\"}\n").await;
        }
        child.wait().await
    })
    .await;
    drop(group);
    if matches!(gracefully, Ok(Ok(_))) {
        return Ok(());
    }
    let _ = child.start_kill();
    match timeout(STOP_TIMEOUT, child.wait()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!("Cannot reap rtex after stopping it: {e}")),
        Err(_) => Err("Cannot reap rtex within the shutdown deadline.".into()),
    }
}

async fn read_frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, String> {
    line.clear();
    read_frame_into(reader, line, limit).await
}

// Retain consumed chunks in `line` if a select cancels the read before the newline.
async fn read_frame_into(
    reader: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, String> {
    loop {
        let bytes = reader
            .fill_buf()
            .await
            .map_err(|e: io::Error| format!("Reading rtex stdout: {e}"))?;
        if bytes.is_empty() {
            return if line.is_empty() {
                Ok(false)
            } else {
                Err("Truncated line on rtex stdout.".into())
            };
        }
        let newline = bytes.iter().position(|&b| b == b'\n');
        let end = newline.unwrap_or(bytes.len());
        if end > limit - line.len() {
            return Err(format!("rtex stdout line exceeds the {limit}-byte limit."));
        }
        line.extend_from_slice(&bytes[..end]);
        reader.consume(end + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(true);
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", deny_unknown_fields)]
enum Event {
    EngineState {
        engine_generation: u64,
        state: String,
        reason: Option<String>,
    },
    Diagnostics {
        source: String,
        items: Vec<Diagnostic>,
    },
    ParagraphUpdate(live::ParagraphUpdate),
    BackgroundScheduled {
        #[serde(rename = "par_id")]
        _par_id: IgnoredAny,
        #[serde(rename = "reasons")]
        _reasons: IgnoredAny,
        #[serde(rename = "edit_id")]
        _edit_id: IgnoredAny,
    },
    LayoutUpdate {
        versions: Versions,
        compile: CompileStatus,
        convergence: Convergence,
        #[serde(rename = "passes")]
        _passes: u32,
        pages_changed: Vec<PageUpdate>,
        pages_total: usize,
        #[serde(rename = "placements")]
        _placements: Vec<IgnoredAny>,
        #[serde(rename = "eligible_paragraphs")]
        _eligible_paragraphs: Vec<u64>,
        pdf_fallback: Option<String>,
        wall_ms: u64,
    },
}

#[derive(Deserialize)]
struct Versions {
    source_revision: u64,
    context_revision: u64,
    #[serde(rename = "engine_generation")]
    _engine_generation: u64,
    layout_version: u64,
}

#[derive(Deserialize)]
#[serde(tag = "state", deny_unknown_fields)]
enum CompileStatus {
    Ok,
    CompiledWithErrors { count: usize },
    Failed,
}

#[derive(Deserialize)]
#[serde(tag = "state", deny_unknown_fields)]
enum Convergence {
    Converged,
    Converging {
        #[serde(rename = "pass")]
        _pass: u32,
        reasons: Vec<String>,
    },
    PassLimitReached {
        passes: u32,
        reasons: Vec<String>,
    },
    Stale {
        pending_since: u64,
    },
}

#[derive(Deserialize)]
struct PageUpdate {
    page: usize,
    exact: bool,
    #[serde(rename = "hash")]
    _hash: u64,
    dl: Value,
}

#[derive(Deserialize)]
struct Diagnostic {
    severity: String,
    file: Option<String>,
    line: Option<i64>,
    message: String,
}

#[cfg(test)]
#[derive(Default)]
struct PendingLayout {
    // Pages can be omitted from the final delta if they were unchanged since a provisional pass.
    pages: BTreeMap<usize, bool>,
    first_page: Option<Value>,
    diagnostics: Vec<String>,
    engine_reason: Option<String>,
}

#[cfg(test)]
impl PendingLayout {
    async fn read(&mut self, reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Layout, String> {
        let mut line = Vec::new();
        let mut bytes_read = 0;
        for _ in 0..MAX_FRAMES {
            if !read_frame(reader, &mut line, MAX_FRAME_BYTES).await? {
                return Err(format!(
                    "rtex exited before returning a converged layout. {CONFIG_HINT}"
                ));
            }
            bytes_read += line.len() + 1;
            if bytes_read > MAX_STDOUT_BYTES {
                return Err("rtex exceeded the total stdout limit.".into());
            }
            let event = serde_json::from_slice::<Event>(&line)
                .map_err(|e| format!("Invalid rtex 0.0.9 event: {}", excerpt(&e.to_string())))?;
            if let Some(layout) = self.update(event)? {
                return Ok(layout);
            }
        }
        Err("rtex exceeded the event limit before returning a converged layout.".into())
    }

    fn update(&mut self, event: Event) -> Result<Option<Layout>, String> {
        let Event::LayoutUpdate {
            versions,
            compile,
            convergence,
            pages_changed,
            pages_total,
            pdf_fallback,
            wall_ms,
            ..
        } = event
        else {
            match event {
                Event::Diagnostics { source, items } if source == "background" => {
                    // Each pass replaces the previous background diagnostics. Prefer errors.
                    self.diagnostics = items
                        .iter()
                        .filter(|item| item.severity == "error")
                        .chain(items.iter().filter(|item| item.severity != "error"))
                        .take(4)
                        .map(Diagnostic::summary)
                        .collect();
                }
                Event::EngineState { reason, .. } => {
                    self.engine_reason = reason.as_deref().map(excerpt)
                }
                _ => {}
            }
            return Ok(None);
        };
        if versions.source_revision != 1 {
            return Err("rtex returned a layout for the wrong source revision.".into());
        }
        match compile {
            CompileStatus::Failed if pages_total == 0 => {
                return Err("TeX typesetting failed and produced no pages.".into());
            }
            CompileStatus::Failed => return Err("TeX typesetting failed.".into()),
            // v0.0.9 uses Converging for terminal compile errors too. Only this upstream
            // provisional marker promises a following pass that could clear the errors.
            CompileStatus::CompiledWithErrors { .. }
                if matches!(&convergence, Convergence::Converging { reasons, .. }
                    if reasons == &["another pass is running"]) => {}
            CompileStatus::CompiledWithErrors { count } => {
                return Err(format!("TeX typesetting reported {count} error(s)."));
            }
            CompileStatus::Ok => {}
        }
        match convergence {
            Convergence::PassLimitReached { passes, reasons } => {
                let reason = reasons
                    .first()
                    .map_or_else(String::new, |r| format!(": {}", excerpt(r)));
                return Err(format!(
                    "TeX did not converge after {passes} passes{reason}."
                ));
            }
            Convergence::Stale { .. } => {
                return Err("rtex returned a stale layout for the scratch source.".into());
            }
            _ => {}
        }
        if pages_total == 0 {
            return Err("TeX typesetting produced no pages.".into());
        }
        self.pages.retain(|number, _| *number <= pages_total);
        let mut previous = 0;
        for page in pages_changed {
            // The upstream installer enumerates present pages in ascending, one-based order.
            if page.page <= previous || page.page > pages_total || !page.valid_display_list() {
                return Err(format!("Invalid rtex display list for page {}.", page.page));
            }
            previous = page.page;
            self.pages.insert(page.page, page.exact);
            if page.page == 1 {
                self.first_page = Some(page.dl);
            }
        }
        if !matches!(convergence, Convergence::Converged) {
            return Ok(None);
        }
        if self.pages.len() != pages_total {
            return Err("rtex converged without supplying display lists for all pages.".into());
        }
        if let Some((page, _)) = self.pages.iter().find(|(_, exact)| !**exact) {
            return Err(format!(
                "rtex did not produce an exact display list for page {page}. PDF fallback is not supported."
            ));
        }
        if pdf_fallback.is_some() {
            return Err("rtex reported a degraded layout. PDF fallback is not supported.".into());
        }
        let first_page = self
            .first_page
            .take()
            .ok_or("rtex did not supply a display list for page 1.")?;
        Ok(Some(Layout {
            first_page,
            pages_total,
            wall_ms,
        }))
    }

    fn with_diagnostics(&self, mut error: String) -> String {
        for diagnostic in &self.diagnostics {
            error.push('\n');
            error.push_str(diagnostic);
        }
        if self.diagnostics.is_empty()
            && let Some(reason) = &self.engine_reason
        {
            error.push('\n');
            error.push_str(reason);
        }
        error
    }
}

impl PageUpdate {
    fn valid_display_list(&self) -> bool {
        // rtex v0.0.9 sets `exact` from the DL's degradation flags, not convergence. An
        // empty Lua flags table can be an array. The renderer validates the contents of `dl`.
        let exact = match &self.dl["flags"] {
            Value::Object(flags) => flags.is_empty(),
            Value::Array(flags) if flags.is_empty() => true,
            _ => return false,
        };
        exact == self.exact
            && self.dl["kind"].as_str() == Some("page")
            && self.dl["unit"].as_str() == Some("sp")
            && self.dl["page"].as_u64() == Some(self.page as u64)
            && ["page_width", "page_height"]
                .iter()
                .all(|key| self.dl[*key].as_i64().is_some_and(|n| n > 0))
            && self.dl["origin"]
                .as_array()
                .is_some_and(|origin| origin.len() == 2 && origin.iter().all(Value::is_i64))
            && ["width", "height", "depth"]
                .iter()
                .all(|key| self.dl[*key].is_i64())
            && self.dl["glyphs"].is_u64()
            && self.dl["fonts"].is_object()
            && self.dl["lines"].is_array()
            && self.dl["other"].is_array()
    }
}

impl Diagnostic {
    fn summary(&self) -> String {
        let message = excerpt(&self.message);
        match (&self.file, self.line) {
            (Some(file), Some(line)) => format!("{}:{line}: {message}", excerpt(file)),
            (Some(file), None) => format!("{}: {message}", excerpt(file)),
            (None, Some(line)) => format!("line {line}: {message}"),
            (None, None) => message,
        }
    }
}

fn excerpt(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .by_ref()
        .take(240)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::future::Future;

    #[cfg(unix)]
    #[test]
    fn does_not_follow_a_symlink_for_the_shared_tex_cache() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("tex-cache");
        secure_cache_dir(&folder).unwrap();
        assert_eq!(
            folder.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        let link = root.path().join("other-cache");
        symlink(&folder, &link).unwrap();
        assert!(secure_cache_dir(&link).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn discovers_the_checkout_engine_with_a_sparse_path() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("target/realtime-tex/target/release/rtex");
        let installed = root.path().join("bin/rtex");
        let app = root.path().join("target/debug/lustrine");
        let test_bin = root.path().join("target/debug/deps/lustrine-tests");
        for file in [&local, &installed] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let search = [installed.parent().unwrap().to_path_buf()];

        let separate_checkout = root.path().join("different-source-tree");
        assert_eq!(
            find_rtex(None, Some(&app), root.path(), &[]).unwrap(),
            local
        );
        assert_eq!(
            find_rtex(None, Some(&test_bin), &separate_checkout, &search).unwrap(),
            local
        );
        assert_eq!(
            find_rtex(None, None, &separate_checkout, &search).unwrap(),
            installed
        );
        assert_eq!(
            find_rtex(Some(installed.clone()), Some(&app), root.path(), &search).unwrap(),
            installed
        );
        assert!(
            find_rtex(
                Some(PathBuf::from("relative/rtex")),
                Some(&app),
                root.path(),
                &search
            )
            .is_err()
        );

        fs::set_permissions(&local, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            find_rtex(None, Some(&app), root.path(), &search).unwrap(),
            installed
        );
        assert!(find_rtex(None, Some(&app), root.path(), &[]).is_err());

        let durable = root.path().join(".lustrine-tools/rtex/bin/rtex");
        fs::create_dir_all(durable.parent().unwrap()).unwrap();
        fs::copy(&installed, &durable).unwrap();
        let relocated = root.path().join("external-cache/debug/lustrine");
        assert_eq!(
            find_rtex(None, Some(&relocated), root.path(), &[]).unwrap(),
            durable
        );
    }

    pub(super) fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    pub(super) fn page(page: usize, exact: bool) -> Value {
        json!({
            "page": page, "exact": exact, "hash": 8306040537759740958_u64,
            "dl": {
                "kind": "page", "unit": "sp", "page": page,
                "page_width": 21313290, "page_height": 23681433, "origin": [4736286, 4736286],
                "width": 0, "height": 0, "depth": 0, "glyphs": 0,
                "fonts": {}, "lines": [], "other": [],
                "flags": if exact { json!([]) } else { json!({"literal": 1}) },
            }
        })
    }

    pub(super) fn layout_event(
        pages_total: usize,
        pages_changed: Vec<Value>,
        convergence: Value,
    ) -> Value {
        json!({
            "event": "LayoutUpdate",
            "versions": {"source_revision": 1, "context_revision": 1, "engine_generation": 0, "layout_version": 1},
            "compile": {"state": "Ok"}, "convergence": convergence,
            "passes": 2, "pages_changed": pages_changed, "pages_total": pages_total,
            "placements": [], "eligible_paragraphs": [], "pdf_fallback": null, "wall_ms": 1204,
        })
    }

    fn replay(frames: &[Value]) -> Result<Layout, String> {
        let mut data = Vec::new();
        for frame in frames {
            serde_json::to_writer(&mut data, frame).unwrap();
            data.push(b'\n');
        }
        run(async {
            let mut pending = PendingLayout::default();
            pending
                .read(&mut BufReader::with_capacity(31, data.as_slice()))
                .await
                .map_err(|error| pending.with_diagnostics(error))
        })
    }

    #[test]
    fn converged_layout_uses_unchanged_first_page_from_provisional_delta() {
        let first = page(1, true);
        let mut provisional = layout_event(
            1,
            vec![first.clone()],
            json!({
                "state": "Converging", "pass": 1, "reasons": ["another pass is running"]
            }),
        );
        provisional["compile"] = json!({"state": "CompiledWithErrors", "count": 1});
        let error = replay(std::slice::from_ref(&provisional)).unwrap_err();
        assert!(
            error.contains("before returning a converged layout"),
            "{error}"
        );
        let converged = layout_event(1, vec![], json!({"state": "Converged"}));
        let layout = replay(&[provisional, converged]).unwrap();
        assert_eq!(layout.first_page, first["dl"]);
        assert_eq!(layout.pages_total, 1);
        assert_eq!(layout.wall_ms, 1204);
    }

    #[test]
    fn converged_layout_rejects_unchanged_nonexact_other_page() {
        let provisional = layout_event(
            2,
            vec![page(1, true), page(2, false)],
            json!({
                "state": "Converging", "pass": 1, "reasons": ["another pass is running"]
            }),
        );
        let converged = layout_event(2, vec![], json!({"state": "Converged"}));
        let error = replay(&[provisional, converged]).unwrap_err();
        assert!(error.contains("exact display list for page 2"), "{error}");
    }

    #[test]
    fn compile_errors_include_latest_diagnostics() {
        let diagnostic = json!({"event": "Diagnostics", "source": "background", "items": [
            {"severity": "error", "file": "./main.tex", "line": 4, "message": "Undefined control sequence.", "context": null}
        ]});
        let mut layout = layout_event(
            1,
            vec![page(1, true)],
            json!({
                "state": "Converging", "pass": 2, "reasons": ["1 compile errors"]
            }),
        );
        layout["compile"] = json!({"state": "CompiledWithErrors", "count": 1});
        let error = replay(&[diagnostic, layout]).unwrap_err();
        assert!(
            error.contains("./main.tex:4: Undefined control sequence."),
            "{error}"
        );
    }

    #[test]
    fn rejects_zero_pages_and_no_convergence() {
        let converged = layout_event(0, vec![], json!({"state": "Converged"}));
        assert!(replay(&[converged]).unwrap_err().contains("no pages"));
        let nonconverged = layout_event(
            1,
            vec![page(1, true)],
            json!({
                "state": "PassLimitReached", "passes": 5, "reasons": ["aux family still changing"]
            }),
        );
        assert!(
            replay(&[nonconverged])
                .unwrap_err()
                .contains("aux family still changing")
        );
    }

    #[test]
    fn rejects_unknown_events_wrong_schema_and_invalid_display_lists() {
        for event in [
            json!({"reply": "request_layout"}),
            json!({"event": "LayoutUpdate"}),
        ] {
            assert!(
                replay(&[event])
                    .unwrap_err()
                    .contains("Invalid rtex 0.0.9 event")
            );
        }
        let mut page = page(1, true);
        page["dl"]["page_width"] = json!("too wide");
        let frame = layout_event(1, vec![page], json!({"state": "Converged"}));
        assert!(
            replay(&[frame])
                .unwrap_err()
                .contains("Invalid rtex display list")
        );
    }

    #[test]
    fn line_reader_caps_unterminated_lines_and_rejects_truncation() {
        run(async {
            let mut line = Vec::new();
            let mut reader = BufReader::with_capacity(2, &b"abc\n1234567"[..]);
            assert!(read_frame(&mut reader, &mut line, 3).await.unwrap());
            assert_eq!(line, b"abc");
            assert!(
                read_frame(&mut reader, &mut line, 3)
                    .await
                    .unwrap_err()
                    .contains("limit")
            );
            let mut reader = BufReader::new(&b"{}"[..]);
            assert!(
                read_frame(&mut reader, &mut line, 3)
                    .await
                    .unwrap_err()
                    .contains("Truncated")
            );
            let mut reader = BufReader::new(&b"not json\n"[..]);
            assert!(
                PendingLayout::default()
                    .read(&mut reader)
                    .await
                    .unwrap_err()
                    .contains("Invalid rtex 0.0.9 event")
            );
        });
    }

    #[test]
    fn source_is_capped_before_engine_discovery() {
        let error = run(typeset("é".repeat(MAX_SOURCE_BYTES / 2 + 1))).unwrap_err();
        assert!(error.contains("source exceeds"), "{error}");
    }

    #[test]
    #[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
    fn real_rtex_typesets_reference_with_shell_escape_disabled() {
        let source = include_str!("../fixtures/first-typesetting.tex").replacen(
            "\\begin{document}",
            r#"\begin{document}\directlua{if not (status.shell_escape == 0) then tex.error("Expected shell escape to be disabled") end}"#,
            1,
        );
        let layout = run(typeset(source)).unwrap();
        assert_eq!(layout.pages_total, 1);
        assert!(layout.first_page["glyphs"].as_u64().unwrap() > 0);
        assert!(crate::render::Page::decode(layout.first_page).is_ok());
    }

    #[test]
    #[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
    fn real_rtex_rejects_nonstandard_pdf_page_origin() {
        let source = r"\documentclass{article}
\pagestyle{empty}
\begin{document}
\pdfvariable horigin=1.5in\relax
A nonstandard PDF origin.
\end{document}";
        let error = run(typeset(source.into())).unwrap_err();
        assert!(
            error.contains("Nonstandard PDF page origin is not supported"),
            "{error}"
        );
    }
}

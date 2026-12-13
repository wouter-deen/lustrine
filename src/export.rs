//! Explicit export, independent of the live preview. Call from a serial blocking worker, not
//! from a Tokio async task.

use crate::{
    document::MAX_SOURCE_BYTES,
    engine::{is_executable, spawn_grouped},
    latex_project::Bundle,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::{Instant, timeout, timeout_at},
};

const PASSES: usize = 2;
const COMPILE_TIMEOUT: Duration = Duration::from_secs(45);
const BIBER_ALLOWANCE: Duration = Duration::from_secs(30);
const REAP_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONSOLE_BYTES: usize = 1024 * 1024;
const DIAGNOSTIC_BYTES: usize = 4 * 1024;

/// Save the UTF-8 source verbatim. Set `replace` only with explicit confirmation for this exact
/// path. A path alone from GPUI's Save dialog is not a replacement authorization.
pub(crate) fn latex(source: &str, path: &Path, replace: bool) -> Result<(), String> {
    check_source(source)?;
    publish(path, replace, |output| output.write_all(source.as_bytes()))
}

pub(crate) fn latex_zip(source: &str, bundle: &Bundle, path: &Path) -> Result<(), String> {
    check_source(source)?;
    publish(path, false, |output| bundle.write_zip(output, source))
}

/// Compile only source the caller has marked as trusted. Shell escape is disabled, but neither
/// LuaLaTeX nor Biber is sandboxed. As with [`latex`], leave `replace` false unless replacement
/// of this exact path was confirmed.
pub(crate) fn pdf(
    source: &str,
    bundle: Option<&Bundle>,
    path: &Path,
    replace: bool,
) -> Result<(), String> {
    pdf_job(source, bundle, path, replace, |_| {})
}

#[cfg(test)]
pub(crate) fn pdf_with_log(source: &str, bundle: &Bundle, path: &Path) -> Result<String, String> {
    let mut log = None;
    pdf_job(source, Some(bundle), path, false, |path| {
        log = Some(fs::read_to_string(path));
    })?;
    log.expect("inspected final pass")
        .map_err(|error| error.to_string())
}

fn pdf_job(
    source: &str,
    bundle: Option<&Bundle>,
    path: &Path,
    replace: bool,
    inspect_log: impl FnOnce(&Path),
) -> Result<(), String> {
    check_source(source)?;
    if !cfg!(unix) {
        return Err("LuaLaTeX PDF export currently requires a Unix host.".into());
    }
    let tex = Tex::load()?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("lustrine-export-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let temp = builder
        .tempdir()
        .map_err(|e| format!("Cannot create a private TeX export directory: {e}"))?;
    let root = temp
        .path()
        .canonicalize()
        .map_err(|e| format!("Cannot resolve the TeX export directory: {e}"))?;
    for name in ["tmp", "texmf-var", "texmf-config"] {
        fs::create_dir(root.join(name))
            .map_err(|e| format!("Cannot prepare the TeX export directory: {e}"))?;
    }
    let (project, main, output) = if let Some(bundle) = bundle {
        let project = root.join("project");
        let output = root.join("output");
        let prefix = bundle.graphics_preamble();
        let source = if prefix.is_empty() {
            std::borrow::Cow::Borrowed(source)
        } else {
            std::borrow::Cow::Owned(format!(
                "{prefix}{}",
                source.strip_prefix('\u{feff}').unwrap_or(source)
            ))
        };
        fs::create_dir(&project)
            .and_then(|()| bundle.stage(&project, &source))
            .and_then(|()| bundle.stage_output_dirs(&output))
            .map_err(|error| {
                format!("Cannot prepare the imported project for PDF export: {error}")
            })?;
        (project, bundle.main(), output)
    } else {
        fs::write(root.join("main.tex"), source)
            .map_err(|e| format!("Cannot write temporary main.tex: {e}"))?;
        (root.clone(), "main.tex", root.clone())
    };

    // TeX Live 2026 checks Lua file writes against TEXMFOUTPUT under openout_any=p.
    fs::create_dir(output.join("texmf-cache"))
        .map_err(|error| format!("Cannot prepare the private LuaLaTeX font cache: {error}"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| format!("Cannot initialize the PDF export worker: {e}"))?;
    let main_file = Path::new(main).file_name().expect("validated entry path");
    let compiled = output.join(main_file).with_extension("pdf");
    let entry = Path::new(".").join(main);
    runtime.block_on(async {
        if let Some(bundle) = bundle {
            bundle.prepare_graphics(&project).await?;
        }
        let mut deadline = Instant::now() + COMPILE_TIMEOUT;
        let mut passes = PASSES;
        let mut pass = 1;
        while pass <= passes {
            if pass > 1 {
                // Keep reference data, but do not mistake a PDF from an earlier pass for new output.
                match fs::remove_file(&compiled) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => {
                        return Err(format!(
                            "Cannot clear the temporary PDF between passes: {e}"
                        ));
                    }
                }
            }
            run_tool(
                &mut tex.command(&root, &project, &output, entry.as_os_str()),
                &format!("LuaLaTeX pass {pass}/{passes}"),
                deadline.min(Instant::now() + COMPILE_TIMEOUT),
            )
            .await?;
            if pass == 1 && bundle.is_some() {
                // The separate, initially empty output directory excludes archived .bcf files.
                let control = compiled.with_extension("bcf");
                if has_local_bibliography(&control, &project)? {
                    // Reserve time for the added bibliography tool and its extra TeX pass.
                    deadline += BIBER_ALLOWANCE;
                    run_tool(
                        &mut tex.biber_command(&root, &project, &output, &control)?,
                        "Biber",
                        deadline.min(Instant::now() + BIBER_ALLOWANCE),
                    )
                    .await?;
                    // Read the new .bbl, then resolve references produced while reading it.
                    passes += 1;
                }
            }
            pass += 1;
        }
        Ok(())
    })?;

    let mut pdf = open_pdf(&compiled)?;
    inspect_log(&compiled.with_extension("log"));
    publish(path, replace, |output| {
        let count = io::copy(&mut (&mut pdf).take(MAX_FILE_BYTES + 1), output)?;
        if count > MAX_FILE_BYTES {
            return Err(io::Error::other("generated PDF exceeds 32 MiB"));
        }
        Ok(())
    })
}

fn has_local_bibliography(control: &Path, project: &Path) -> Result<bool, String> {
    let read_error = |e| {
        format!(
            "Cannot read the Biber control file {}: {e}",
            control.display()
        )
    };
    let metadata = match control.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(read_error(e)),
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err("The Biber control file must be a regular file no larger than 32 MiB.".into());
    }
    let mut xml = String::new();
    File::open(control)
        .map_err(read_error)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(read_error)?;
    if xml.len() as u64 > MAX_FILE_BYTES || xml.contains("<!DOCTYPE") {
        return Err("Unsupported Biber control file (oversized or contains a DTD).".into());
    }

    // Biber can fetch remote data itself. Accept only the standard biblatex records for
    // plain, bundled BibTeX files; this is not a general XML parser or an untrusted-source sandbox.
    let unsupported = || {
        "PDF export with Biber requires local, bundled BibTeX files named by plain relative paths (no URLs or globs).".to_owned()
    };
    let mut found = false;
    for (index, _) in xml.match_indices('<') {
        let tag = &xml[index + 1..];
        let name = tag
            .split(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
            .next()
            .unwrap_or_default();
        if name.rsplit(':').next() != Some("datasource") {
            continue;
        }
        let (header, rest) = tag.split_once('>').ok_or_else(unsupported)?;
        let attrs = header
            .strip_prefix(r#"bcf:datasource type="file" datatype="bibtex""#)
            .ok_or_else(unsupported)?;
        if !attrs.split_ascii_whitespace().all(|attr| {
            attr == r#"glob="false""#
                || attr
                    .strip_prefix("encoding=\"")
                    .and_then(|value| value.strip_suffix('"'))
                    .is_some_and(|value| {
                        value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    })
        }) {
            return Err(unsupported());
        }
        let (source, close) = rest.split_once('<').ok_or_else(unsupported)?;
        if !close.starts_with("/bcf:datasource>") || source.contains([':', '&', '\\', '\0']) {
            return Err(unsupported());
        }
        let path = Path::new(source.trim());
        if path.is_absolute()
            || !project
                .join(path)
                .canonicalize()
                .is_ok_and(|resolved| resolved.starts_with(project) && resolved.is_file())
        {
            return Err(format!(
                "Biber bibliography file is not bundled with the imported project: {source:?}."
            ));
        }
        found = true;
    }
    Ok(found)
}

fn check_source(source: &str) -> Result<(), String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "TeX source exceeds the {MAX_SOURCE_BYTES}-byte limit."
        ));
    }
    Ok(())
}

fn publish(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|_| path.file_name().is_some())
        .ok_or_else(|| format!("Choose a destination filename, not {}.", path.display()))?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let error = |e| format!("Cannot export to {}: {e}", path.display());
    // Stage on the destination filesystem. No existing destination is opened for writing.
    let mut staged = tempfile::Builder::new()
        .prefix(".lustrine-export-")
        .tempfile_in(parent)
        .map_err(error)?;
    write(staged.as_file_mut()).map_err(error)?;
    staged.as_file().sync_all().map_err(error)?;
    let result = if replace {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    };
    result.map(|_| ()).map_err(|e| {
        if !replace && e.error.kind() == io::ErrorKind::AlreadyExists {
            format!(
                "{} already exists. Choose another filename or confirm replacement.",
                path.display()
            )
        } else {
            error(e.error)
        }
    })
}

pub(crate) fn tex_binary() -> Result<PathBuf, String> {
    Tex::load().map(|tex| tex.binary)
}

struct Tex {
    binary: PathBuf,
    path: OsString,
}

impl Tex {
    fn load() -> Result<Self, String> {
        let cwd =
            env::current_dir().map_err(|e| format!("Cannot resolve working directory: {e}"))?;
        let paths: Vec<_> = env::var_os("PATH")
            .iter()
            .flat_map(env::split_paths)
            .map(|dir| cwd.join(dir))
            .collect();
        let fallback = cfg!(target_os = "macos").then(|| Path::new("/Library/TeX/texbin"));
        let binary = Self::find(
            &cwd,
            env::var_os("RTEX_TEXLIVE_BIN").as_deref(),
            &paths,
            fallback,
        )?;
        // Put the selected install first for any TeX helpers. Keep the lualatex symlink name:
        // LuaHBTeX uses argv[0] to choose its format.
        let path = env::join_paths(
            binary
                .parent()
                .into_iter()
                .chain(paths.iter().map(PathBuf::as_path)),
        )
        .map_err(|e| format!("Invalid PATH for LuaLaTeX: {e}"))?;
        Ok(Self { binary, path })
    }

    fn find(
        cwd: &Path,
        configured: Option<&OsStr>,
        paths: &[PathBuf],
        fallback: Option<&Path>,
    ) -> Result<PathBuf, String> {
        if let Some(dir) = configured {
            if dir.is_empty() {
                return Err("RTEX_TEXLIVE_BIN is empty; unset it or set it to the directory containing lualatex.".into());
            }
            let binary = cwd.join(dir).join("lualatex");
            return if is_executable(&binary) {
                Ok(binary)
            } else {
                Err(format!(
                    "RTEX_TEXLIVE_BIN does not provide an executable LuaLaTeX: {}",
                    binary.display()
                ))
            };
        }
        paths.iter()
            .map(PathBuf::as_path)
            .chain(fallback)
            .map(|dir| dir.join("lualatex"))
            .find(|binary| is_executable(binary))
            .ok_or_else(|| "LuaLaTeX was not found. Install TeX Live (MacTeX on macOS) or set RTEX_TEXLIVE_BIN to its binary directory.".into())
    }

    fn command(&self, root: &Path, project: &Path, output: &Path, main: &OsStr) -> Command {
        let mut command = self.limited_command(root, project, output, "32768");
        let mut output_arg = OsString::from("-output-directory=");
        output_arg.push(output);
        command
            .arg(&self.binary)
            .args([
                "-no-shell-escape",
                "-interaction=nonstopmode",
                "-halt-on-error",
                "-file-line-error",
                "-output-format=pdf",
            ])
            .arg(output_arg)
            .arg(main);
        command
    }

    fn biber_command(
        &self,
        root: &Path,
        project: &Path,
        output: &Path,
        control: &Path,
    ) -> Result<Command, String> {
        let binary = self.binary.with_file_name("biber");
        if !is_executable(&binary) {
            return Err(format!(
                "This imported project requires Biber, but {} is not executable. Install Biber in the selected TeX Live distribution.",
                binary.display()
            ));
        }
        // MacTeX's universal Biber extracts a native executable exceeding the
        // TeX pass's file limit. Keep a separate bounded allowance for this step.
        let mut command = self.limited_command(root, project, output, "262144");
        // Biber finds the .bcf in the output directory and data files relative to the project.
        // Pass a basename: older Biber versions prepend the output directory to its log path.
        command
            .arg(binary)
            .args(["--noconf", "--output-directory"])
            .arg(output)
            .arg("--")
            .arg(control.file_name().expect("generated control filename"));
        Ok(command)
    }

    fn limited_command(&self, root: &Path, project: &Path, output: &Path, blocks: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        // Install a hard per-file limit before exec. The shell sees only fixed code; the binary
        // path and arguments are separate words. sh implementations use 512- or 1024-byte blocks.
        command
            .args([
                "-c",
                "ulimit -f \"$1\" || exit 125; shift; exec \"$@\"",
                "lustrine-export",
                blocks,
            ])
            .current_dir(project)
            .env_clear()
            .env("PATH", &self.path)
            .env("shell_escape", "f")
            .env("openout_any", "p")
            .env("TMPDIR", root.join("tmp"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("TEXMFVAR", root.join("texmf-var"))
            .env("TEXMFCACHE", output.join("texmf-cache"))
            .env("TEXMFCONFIG", root.join("texmf-config"))
            .env("TEXMFOUTPUT", output)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for name in ["HOME", "TEXMFHOME", "TEXMFCNF", "TEXINPUTS", "LUAINPUTS"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }
}

async fn run_tool(command: &mut Command, step: &str, deadline: Instant) -> Result<(), String> {
    let failure = |error| format!("PDF export failed on {step}: {error}");
    if Instant::now() >= deadline {
        return Err(failure(timeout_message()));
    }
    let (mut child, group) =
        spawn_grouped(command).map_err(|e| failure(format!("Cannot launch process: {e}")))?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let mut out_tail = Vec::new();
    let mut err_tail = Vec::new();
    let result = timeout_at(deadline, async {
        let (status, (), ()) = tokio::try_join!(
            async {
                child
                    .wait()
                    .await
                    .map_err(|e| format!("Cannot wait for process: {e}"))
            },
            read_console(stdout, "stdout", &mut out_tail),
            read_console(stderr, "stderr", &mut err_tail),
        )?;
        if status.success() {
            Ok(())
        } else if status.code() == Some(125) {
            Err("Cannot set the temporary TeX file size limit.".into())
        } else {
            Err(format!("Process exited with {status}."))
        }
    })
    .await
    .unwrap_or_else(|_| Err(timeout_message()));
    // Kill the entire Unix process group, including on early stream errors and timeout.
    drop(group);
    if let Err(error) = result {
        let _ = child.start_kill();
        let mut error = failure(error);
        for tail in [&out_tail, &err_tail] {
            let message = String::from_utf8_lossy(tail);
            if !message.trim().is_empty() {
                error.push('\n');
                error.push_str(message.trim());
            }
        }
        if !matches!(timeout(REAP_TIMEOUT, child.wait()).await, Ok(Ok(_))) {
            error.push_str("\nThe process did not shut down cleanly.");
        }
        return Err(error);
    }
    Ok(())
}

fn timeout_message() -> String {
    "PDF compilation exceeded its time limit.".into()
}

async fn read_console(
    mut input: impl AsyncRead + Unpin,
    name: &str,
    tail: &mut Vec<u8>,
) -> Result<(), String> {
    let mut buffer = [0; DIAGNOSTIC_BYTES];
    let mut total = 0;
    loop {
        let n = input
            .read(&mut buffer)
            .await
            .map_err(|e| format!("Cannot read {name}: {e}"))?;
        if n == 0 {
            return Ok(());
        }
        let discard = (tail.len() + n).saturating_sub(DIAGNOSTIC_BYTES);
        tail.drain(..discard);
        tail.extend_from_slice(&buffer[..n]);
        total += n;
        if total > MAX_CONSOLE_BYTES {
            return Err(format!(
                "{name} exceeded the {MAX_CONSOLE_BYTES}-byte limit."
            ));
        }
    }
}

fn open_pdf(path: &Path) -> Result<File, String> {
    let metadata = path.symlink_metadata()
        .map_err(|e| format!("LuaLaTeX did not produce main.pdf: {e}. Check that the document emits at least one page."))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err("LuaLaTeX output must be a regular PDF file no larger than 32 MiB.".into());
    }
    let read_error = |e| format!("Cannot read the generated main.pdf: {e}");
    let mut file = File::open(path).map_err(read_error)?;
    let mut header = [0; 5];
    let mut trailer = [0; 64];
    let tail_len = metadata.len().min(trailer.len() as u64) as usize;
    let trailer = &mut trailer[..tail_len];
    file.read_exact(&mut header).map_err(read_error)?;
    file.seek(SeekFrom::End(-(tail_len as i64)))
        .map_err(read_error)?;
    file.read_exact(trailer).map_err(read_error)?;
    let end = trailer
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    if &header != b"%PDF-" || !trailer[..end].ends_with(b"%%EOF") {
        return Err("LuaLaTeX did not produce a complete main.pdf.".into());
    }
    file.rewind().map_err(read_error)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latex_is_verbatim_and_replacement_is_explicit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Doc é.tex");
        let source = "\u{feff}% café\r\n\\documentclass{article}\r\n";
        latex(source, &path, false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
        let error = latex("different", &path, false).unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
        latex("different", &path, true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"different");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn no_clobber_is_checked_at_commit_and_partial_write_is_not_published() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("result.tex");
        let error = publish(&path, false, |staged| {
            staged.write_all(b"export")?;
            fs::write(&path, b"created while exporting")
        })
        .unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert!(
            publish(&path, true, |staged| {
                staged.write_all(b"partial export")?;
                Err(io::Error::other("simulated write failure"))
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"created while exporting");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn explicit_texlive_directory_is_authoritative_then_path_then_fallback() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        for dir in ["explicit bin", "path bin", "fallback bin"] {
            fs::create_dir(cwd.join(dir)).unwrap();
            let executable = cwd.join(dir).join("lualatex");
            fs::write(&executable, "#!/bin/sh\n").unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = [cwd.join("path bin")];
        let fallback = cwd.join("fallback bin");
        let find = |dir| Tex::find(cwd, dir, &paths, Some(&fallback));
        assert_eq!(
            find(Some(OsStr::new("explicit bin"))).unwrap(),
            cwd.join("explicit bin/lualatex")
        );
        let error = find(Some(OsStr::new("missing"))).unwrap_err();
        assert!(
            error.contains("RTEX_TEXLIVE_BIN") && error.contains("missing/lualatex"),
            "{error}"
        );
        assert!(find(Some(OsStr::new(""))).is_err());
        assert_eq!(find(None).unwrap(), paths[0].join("lualatex"));
        assert_eq!(
            Tex::find(cwd, None, &[], Some(&fallback)).unwrap(),
            fallback.join("lualatex")
        );
    }

    #[test]
    fn oversized_source_and_pdf_and_incomplete_pdf_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("main.pdf");
        let source = "é".repeat(MAX_SOURCE_BYTES / 2 + 1);
        assert!(
            pdf(&source, None, &path, false)
                .unwrap_err()
                .contains("source exceeds")
        );
        assert!(
            latex(&source, &path, false)
                .unwrap_err()
                .contains("source exceeds")
        );
        assert!(!path.exists());
        fs::write(&path, b"%PDF-1.5\ntruncated").unwrap();
        assert!(open_pdf(&path).unwrap_err().contains("complete main.pdf"));
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(open_pdf(&path).unwrap_err().contains("32 MiB"));
    }

    #[test]
    fn console_caps_output_and_keeps_recent_diagnostics() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut bytes = vec![b'x'; MAX_CONSOLE_BYTES];
        bytes.extend_from_slice(b"end");
        let mut tail = Vec::new();
        let error = runtime
            .block_on(read_console(&bytes[..], "stderr", &mut tail))
            .unwrap_err();
        assert!(error.contains("stderr exceeded"), "{error}");
        assert_eq!(tail.len(), DIAGNOSTIC_BYTES);
        assert!(tail.ends_with(b"end"));
    }

    #[cfg(unix)]
    #[test]
    fn compiler_cannot_write_an_unbounded_log() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().unwrap();
        let binary = temp.path().join("fake tex");
        fs::write(
            &binary,
            "#!/bin/sh\nexec /bin/dd if=/dev/zero of=main.log bs=1048576 count=33\n",
        )
        .unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let tex = Tex {
            binary,
            path: OsString::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            run_tool(
                &mut tex.command(
                    temp.path(),
                    temp.path(),
                    temp.path(),
                    OsStr::new("main.tex"),
                ),
                "LuaLaTeX pass 1/2",
                Instant::now() + COMPILE_TIMEOUT,
            )
            .await
            .unwrap_err();
        });
        let size = fs::metadata(temp.path().join("main.log")).unwrap().len();
        assert!(size > 0 && size <= MAX_FILE_BYTES, "log size: {size}");
    }

    #[cfg(unix)]
    #[test]
    fn deadline_cancels_a_compiler_with_open_pipes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 & wait"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let error = runtime.block_on(async {
            run_tool(
                &mut cmd,
                "Biber",
                Instant::now() + Duration::from_millis(100),
            )
            .await
            .unwrap_err()
        });
        assert!(error.contains("Biber: PDF compilation exceeded"), "{error}");
        assert!(!error.contains("did not shut down"), "{error}");
    }

    #[test]
    fn biber_control_requires_bundled_local_datasources() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(project.join("refs")).unwrap();
        fs::write(project.join("refs/references.bib"), "").unwrap();
        fs::write(temp.path().join("external.bib"), "").unwrap();
        let control = temp.path().join("paper.bcf");
        let write_control = |body: &str| {
            fs::write(&control, format!("<bcf:bibdata>{body}</bcf:bibdata>")).unwrap();
        };
        let datasource = |name| {
            format!(r#"<bcf:datasource type="file" datatype="bibtex">{name}</bcf:datasource>"#)
        };

        assert!(!has_local_bibliography(&control, &project).unwrap());
        write_control("");
        assert!(!has_local_bibliography(&control, &project).unwrap());
        write_control(&datasource("refs/references.bib"));
        assert!(has_local_bibliography(&control, &project).unwrap());
        for name in [
            "https://example.invalid/references.bib",
            "http&#58;//example.invalid/refs.bib",
            "../external.bib",
            "missing.bib",
        ] {
            write_control(&format!(
                "{}{}",
                datasource("refs/references.bib"),
                datasource(name)
            ));
            let error = has_local_bibliography(&control, &project).unwrap_err();
            assert!(error.contains("Biber"), "{name}: {error}");
        }
        write_control(
            r#"<bcf:datasource type="file" datatype="bibtex" glob="true">refs/*.bib</bcf:datasource>"#,
        );
        assert!(has_local_bibliography(&control, &project).is_err());
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires TeX Live with compatible LuaLaTeX, biblatex, and Biber"]
    fn real_biber_export_resolves_an_imported_bibliography() {
        let input = tempfile::tempdir().unwrap();
        let source = r#"\documentclass{article}
\usepackage[backend=biber]{biblatex}
\addbibresource{refs/references.bib}
\AtEveryBibitem{\label{bib:fixture}}
\begin{document}
\pdfvariable compresslevel=0\relax
A citation \cite{fixture}.
\printbibliography
\ifcsname r@bib:fixture\endcsname
  \pdfextension literal direct {/LustrineBibliographyResolved BMC EMC}
\fi
\end{document}"#;
        fs::create_dir(input.path().join("paper")).unwrap();
        fs::create_dir(input.path().join("refs")).unwrap();
        fs::write(input.path().join("paper/report.tex"), source).unwrap();
        fs::write(
            input.path().join("refs/references.bib"),
            "@book{fixture, author={Ada Author}, title={Local Reference}, year={2026}}",
        )
        .unwrap();
        let document = crate::latex_project::import(input.path()).unwrap();
        drop(input);

        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().join("bibliography.pdf");
        pdf(
            &document.generate().source,
            document.latex_project.as_deref(),
            &path,
            false,
        )
        .unwrap();
        let result = fs::read(path).unwrap();
        let marker = b"/LustrineBibliographyResolved BMC EMC";
        assert!(
            result.windows(marker.len()).any(|bytes| bytes == marker),
            "a bibliography entry and its post-Biber reference should both be resolved"
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires TeX Live with compatible LuaLaTeX, biblatex, and Biber"]
    fn real_biber_export_resolves_a_native_managed_bibliography() {
        use crate::document::{BlockKind, Document};
        use crate::latex_project::{BibliographyStyle, MANAGED_BIBTEX};

        let mut document = Document::new();
        document.latex_project = Some(
            Bundle::with_bibtex(
                None,
                MANAGED_BIBTEX.into(),
                "@book{fixture, author={Ada Author}, title={Local Reference}, year={2026}}".into(),
            )
            .unwrap()
            .with_bibliography_style(BibliographyStyle::AuthorYear)
            .unwrap(),
        );
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = r"A citation \cite{fixture}.".into();
        document.preamble =
            r"\AtEveryBibitem{\typeout{Lustrine bibliography item: \thefield{entrykey}}}".into();

        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().join("bibliography.pdf");
        let log = pdf_with_log(
            &document.generate().source,
            document.latex_project.as_deref().unwrap(),
            &path,
        )
        .unwrap();
        assert!(log.contains("authoryear.bbx") && log.contains("authoryear.cbx"));
        assert!(!log.contains("Citation 'fixture'"));
        assert!(log.contains("Lustrine bibliography item: fixture"), "{log}");
        assert!(fs::read(path).unwrap().starts_with(b"%PDF-"));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires TeX Live with the new-project default packages, xcolor, and microtype"]
    fn real_lualatex_managed_packages() {
        use crate::document::{BlockKind, Document};

        let mut document = Document::new();
        document.packages.get_mut("hyperref").unwrap().extend([
            ("urlcolor".into(), "cyan".into()),
            ("bookmarksdepth".into(), "2".into()),
        ]);
        document.packages.insert(
            "xcolor".into(),
            [("dvipsnames".into(), "true".into())].into(),
        );
        document.packages.insert(
            "microtype".into(),
            [("expansion".into(), "false".into())].into(),
        );
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = concat!(
            r"\textcolor{RoyalBlue}{Managed color.} \href{https://example.com}{Web link.} ",
            r"\enquote{Default quote styling.}",
        )
        .into();
        let source = document.generate().source;
        assert!(source.find("{xcolor}").unwrap() < source.find("{hyperref}").unwrap());
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("packages.pdf");
        pdf(&source, None, &dest, false).unwrap();
        assert!(fs::read(dest).unwrap().starts_with(b"%PDF-"));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires LuaLaTeX with TeX Live (no rtex needed)"]
    fn real_lualatex_custom_layout_and_body_size() {
        use crate::document::{BlockKind, Document, FontSize, Length, Orientation, PaperSize};

        let mut document = Document::new();
        let mut layout = document.settings.page_layout();
        layout.paper = PaperSize::A4;
        layout.orientation = Orientation::Landscape;
        layout.margins.left = Length::from_cm("4.25").unwrap();
        document.settings.set_page_layout(layout);
        document.settings.font_size = FontSize::from_points("13.5").unwrap();
        document.blocks[0].kind = BlockKind::RawLatex;
        document.blocks[0].text = r#"\makeatletter
\ifdim\f@size pt=13.5pt\else\errmessage{Incorrect body size}\fi
\small Small text.\par\normalsize
\ifdim\f@size pt=13.5pt\else\errmessage{Incorrect restored body size}\fi
\makeatother
\directlua{
  assert(math.abs(tex.dimen.paperwidth - tex.sp("297mm")) < 10)
  assert(math.abs(tex.dimen.paperheight - tex.sp("210mm")) < 10)
  assert(math.abs(tex.dimen.textwidth - tex.sp("22.45cm")) < 10)
}
Custom layout and body size."#
            .into();
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("layout.pdf");
        pdf(&document.generate().source, None, &dest, false).unwrap();
        assert!(fs::read(dest).unwrap().starts_with(b"%PDF-"));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires LuaLaTeX with TeX Live (no rtex needed)"]
    fn real_lualatex_export() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("export.pdf");
        let source = r#"\documentclass{article}
\begin{document}
\directlua{assert(status.shell_escape == 0)}
\pdfvariable compresslevel=0\relax
\pdfvariable horigin=.75in\relax
\ifcsname r@sec:target\endcsname
  \pdfextension literal direct {/LustrineRefResolved BMC EMC}
\fi
See section \ref{sec:target}.
\section{Target}\label{sec:target}
\end{document}"#;
        pdf(source, None, &path, false).unwrap();
        let good = fs::read(&path).unwrap();
        assert!(good.starts_with(b"%PDF-"));
        assert!(good.ends_with(b"%%EOF\n"));
        let marker = b"/LustrineRefResolved BMC EMC";
        assert!(
            good.windows(marker.len()).any(|bytes| bytes == marker),
            "reference was not defined by the second pass"
        );

        let invalid = source.replace(
            "\\pdfextension literal direct {/LustrineRefResolved BMC EMC}",
            "\\LustrineTestUndefined",
        );
        let error = pdf(&invalid, None, &path, true).unwrap_err();
        assert!(
            error.contains("pass 2/2")
                && error.contains("main.tex:")
                && error.contains("Undefined control sequence"),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), good);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}

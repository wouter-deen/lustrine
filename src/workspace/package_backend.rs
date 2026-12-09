//! Blocking TeX Live operations for a background worker outside a Tokio runtime.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    process::Command,
    time::timeout,
};

use crate::{
    engine::{is_executable, spawn_grouped},
    export::tex_binary,
};

const PATH_TIMEOUT: Duration = Duration::from_secs(8);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(45);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StorePackage {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) installed: bool,
}

pub(super) struct RepositoryCatalog {
    pub(super) packages: Vec<StorePackage>,
    pub(super) source: Repository,
}

#[derive(Clone)]
pub(super) struct Repository {
    directory: PathBuf,
    archive_year: Option<u16>,
}

impl Repository {
    pub(super) fn archive_year(&self) -> Option<u16> {
        self.archive_year
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            directory: PathBuf::new(),
            archive_year: None,
        }
    }
}

/// The `.sty` basenames in LuaLaTeX's TeX trees, not TeX Live distribution IDs.
pub(super) fn installed() -> Result<BTreeSet<String>, String> {
    let tex = TexTools::load()?;
    // Have Kpathsea expand the search directories (including `//`) rather than
    // approximating its path syntax. Drop relative paths before recursive expansion.
    let mut show_path = tex.kpathsea()?;
    show_path.arg("--show-path=tex");
    let paths = run(
        show_path,
        "read LuaLaTeX search paths",
        PATH_TIMEOUT,
        "Check your TeX Live configuration.",
    )?;
    let paths = path_list(&paths)?;
    let Some(paths) = absolute_search_paths(paths)? else {
        return Ok(BTreeSet::new());
    };
    let mut expand = OsString::from("--expand-path=");
    expand.push(paths);
    let mut kpsewhich = tex.kpathsea()?;
    kpsewhich.arg(expand);
    let paths = run(
        kpsewhich,
        "expand LuaLaTeX search paths",
        PATH_TIMEOUT,
        "Check your TeX Live configuration.",
    )?;
    sty_names(path_list(&paths)?)
}

/// Presence of the sibling tools only; no permission or repository probe.
pub(super) fn installer_available() -> bool {
    TexTools::load().and_then(|tex| tex.manager(None)).is_ok()
}

/// Query TeX Live only in response to a search. Never change its saved repository.
/// The installed flag comes from tlmgr's local database, not from `.sty` names.
pub(super) fn catalog() -> Result<RepositoryCatalog, String> {
    catalog_with(&TexTools::load()?)
}

fn catalog_with(tex: &TexTools) -> Result<RepositoryCatalog, String> {
    let (packages, archive_year) = match query_repository(tex, None) {
        Ok(packages) => (packages, None),
        Err(error) => {
            let Some(year) = mismatched_release(&error) else {
                return Err(error);
            };
            let packages = query_repository(tex, Some(year)).map_err(|error| {
                format!("The configured mirror is for a newer TeX Live release, and the TeX Live {year} archive could not be loaded. {error}")
            })?;
            (packages, Some(year))
        }
    };
    Ok(RepositoryCatalog {
        packages,
        source: Repository {
            directory: tex.directory.clone(),
            archive_year,
        },
    })
}

fn mismatched_release(error: &str) -> Option<u16> {
    error.lines().find_map(|line| {
        let (_, years) = line.split_once("Local TeX Live (")?;
        let (local, remote) = years.split_once(") is older than remote repository (")?;
        let local: u16 = local.parse().ok()?;
        let remote: u16 = remote.trim_end().strip_suffix(").")?.parse().ok()?;
        ((2008..=2099).contains(&local) && local < remote).then_some(local)
    })
}

fn query_repository(
    tex: &TexTools,
    archive_year: Option<u16>,
) -> Result<Vec<StorePackage>, String> {
    let mut command = tex.manager(archive_year)?;
    // `info --data` emits CSV; older tlmgr rejects `--machine-readable` for info.
    command.args([
        "info",
        "--only-remote",
        "--data",
        "name,shortdesc,installed",
    ]);
    let output = run(
        command,
        "browse the TeX Live repository",
        CATALOG_TIMEOUT,
        REPOSITORY_HINT,
    )?;
    parse_catalog(&String::from_utf8_lossy(&output.stdout))
}

/// Install exactly the requested distribution ID (and its tlmgr dependencies).
/// Call only after explicit user confirmation; never retries or switches trees.
pub(super) fn install(name: &str, repository: &Repository) -> Result<(), String> {
    if !valid_id(name) {
        return Err(
            "Invalid TeX Live package ID. Choose a package from the repository list.".into(),
        );
    }
    static INSTALL: Mutex<()> = Mutex::new(());
    let _guard = INSTALL
        .try_lock()
        .map_err(|_| "A TeX Live package install is already in progress.".to_owned())?;
    install_with(&TexTools::load()?, name, repository)
}

fn install_with(tex: &TexTools, name: &str, repository: &Repository) -> Result<(), String> {
    if tex.directory != repository.directory {
        return Err("The active TeX installation changed. Restart Lustrine and search the repository again before installing.".into());
    }
    let mut command = tex.manager(repository.archive_year)?;
    command.args(["install", name]);
    const INSTALL_HINT: &str = "Check your connection and configured TeX Live repository. Check the installed packages before retrying; tlmgr may have made partial changes.";
    let output = run(
        command,
        &format!("install {name}"),
        INSTALL_TIMEOUT,
        INSTALL_HINT,
    )?;

    // Some tlmgr versions can log an unpack failure without returning a failing
    // status. Verify the requested ID in the local database, without a second fetch.
    let mut check = tex.command("tlmgr")?;
    check.args(["info", "--only-installed", "--data", "name,installed", name]);
    let expected = format!("{name},1");
    let verification = run(
        check,
        &format!("verify the installation of {name}"),
        PATH_TIMEOUT,
        INSTALL_HINT,
    );
    let problem = match verification {
        Ok(result)
            if String::from_utf8_lossy(&result.stdout)
                .lines()
                .any(|line| line == expected) =>
        {
            return Ok(());
        }
        Err(error) => error,
        Ok(_) => INSTALL_HINT.into(),
    };
    Err(format!(
        "TeX Live did not confirm installation of {name}. {problem}\n{}",
        diagnostic(&output)
    ))
}

struct TexTools {
    directory: PathBuf,
    path: OsString,
}

impl TexTools {
    fn load() -> Result<Self, String> {
        let binary = tex_binary()?;
        let directory = binary
            .parent()
            .filter(|dir| dir.is_absolute())
            .ok_or("The configured LuaLaTeX executable must have an absolute path.")?;
        // Pin a symlinked selector such as MacTeX's texbin for this operation.
        let directory = directory.canonicalize().map_err(|error| {
            format!("Cannot resolve the selected TeX Live binary directory: {error}")
        })?;
        let original = env::var_os("PATH").unwrap_or_default();
        let path = env::join_paths(
            std::iter::once(directory.to_path_buf())
                .chain(env::split_paths(&original).filter(|dir| dir.is_absolute())),
        )
        .map_err(|error| format!("Invalid TeX Live helper PATH: {error}"))?;
        Ok(Self { directory, path })
    }

    fn tool(&self, name: &str) -> Result<PathBuf, String> {
        let tool = self.directory.join(name);
        if !is_executable(&tool) {
            return Err(format!(
                "The selected LuaLaTeX installation has no executable {name} at {}. Install a complete TeX Live distribution or select its binary directory with RTEX_TEXLIVE_BIN.",
                tool.display()
            ));
        }
        Ok(tool)
    }

    fn command(&self, name: &str) -> Result<Command, String> {
        let mut command = Command::new(self.tool(name)?);
        command
            .current_dir(&self.directory)
            .env("PATH", &self.path)
            .env("LC_ALL", "C");
        Ok(command)
    }

    fn kpathsea(&self) -> Result<Command, String> {
        let mut command = self.command("kpsewhich")?;
        // Match the LuaLaTeX export environment without using a project directory.
        command
            .env_clear()
            .env("PATH", &self.path)
            .env("LC_ALL", "C");
        for key in ["HOME", "TEXMFHOME", "TEXMFCNF", "TEXINPUTS", "LUAINPUTS"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        command.args(["--progname=lualatex", "--engine=luahbtex"]);
        Ok(command)
    }

    fn manager(&self, archive_year: Option<u16>) -> Result<Command, String> {
        // tlmgr also asks kpsewhich for installation paths via PATH.
        self.tool("kpsewhich")?;
        let mut command = self.command("tlmgr")?;
        command.arg("--verify-repo=all");
        if let Some(year) = archive_year {
            // Per-command override to the historic mirror linked by TUG. The
            // archive still has to pass tlmgr verification, just like the live mirror.
            command.arg("--repository").arg(format!(
                "https://ftp.math.utah.edu/pub/tex/historic/systems/texlive/{year}/tlnet-final"
            ));
        }
        Ok(command)
    }
}

fn path_list(output: &Output) -> Result<&str, String> {
    std::str::from_utf8(&output.stdout)
        .map(|text| text.trim_end_matches(['\r', '\n']))
        .map_err(|_| "LuaLaTeX returned a search path that is not valid UTF-8.".into())
}

fn absolute_search_paths(paths: &str) -> Result<Option<OsString>, String> {
    let absolute: Vec<_> = env::split_paths(paths)
        .filter(|path| {
            path.to_str().is_some_and(|path| {
                Path::new(path.strip_prefix("!!").unwrap_or(path)).is_absolute()
            })
        })
        .collect();
    if absolute.is_empty() {
        return Ok(None);
    }
    env::join_paths(absolute)
        .map(Some)
        .map_err(|error| format!("Invalid LuaLaTeX search path: {error}"))
}

fn sty_names(paths: &str) -> Result<BTreeSet<String>, String> {
    let deadline = Instant::now() + PATH_TIMEOUT;
    let mut visited = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut entries = 0;
    for directory in env::split_paths(paths).filter(|dir| dir.is_absolute()) {
        if !visited.insert(directory.clone()) {
            continue;
        }
        if Instant::now() >= deadline {
            return Err("Reading the LuaLaTeX search paths timed out. Check TEXINPUTS and any slow or unavailable TeX trees.".into());
        }
        let Ok(children) = fs::read_dir(&directory) else {
            continue;
        };
        for child in children {
            entries += 1;
            if entries > MAX_ENTRIES || Instant::now() >= deadline {
                return Err("The LuaLaTeX search paths are too large or slow to scan. Check TEXINPUTS and any custom TeX trees.".into());
            }
            let Ok(child) = child else { continue };
            let file = child.file_name();
            let file = Path::new(&file);
            if file.extension() == Some(OsStr::new("sty"))
                && let Some(name) = file.file_stem().and_then(OsStr::to_str)
                && !name.chars().any(char::is_control)
                && child.path().is_file()
            {
                names.insert(name.to_owned());
            }
        }
    }
    Ok(names)
}

fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
        && !id.contains("..")
        && !id.ends_with('.')
}

fn catalog_row(line: &str) -> Option<StorePackage> {
    let (name, rest) = line.split_once(',')?;
    let (description, installed) = rest.rsplit_once(',')?;
    if !valid_id(name) {
        return None;
    }
    let installed = match installed {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    // tlmgr quotes shortdesc and escapes embedded quotes as \" (not RFC CSV "").
    let description = if description.is_empty() {
        String::new()
    } else {
        description
            .strip_prefix('"')?
            .strip_suffix('"')?
            .replace("\\\"", "\"")
    };
    Some(StorePackage {
        name: name.into(),
        description,
        installed,
    })
}

fn parse_catalog(text: &str) -> Result<Vec<StorePackage>, String> {
    let mut packages = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let package = catalog_row(line).ok_or_else(|| format!(
            "TeX Live returned an unexpected repository record on line {}. Check that the selected installation has a compatible tlmgr.", index + 1,
        ))?;
        if packages.insert(package.name.clone(), package).is_some() {
            return Err(
                "TeX Live returned duplicate package IDs. Check the configured repositories."
                    .into(),
            );
        }
    }
    if packages.is_empty() {
        return Err("TeX Live returned an empty repository catalog. Check the configured repository and try again.".into());
    }
    Ok(packages.into_values().collect())
}

const REPOSITORY_HINT: &str =
    "Check your connection and configure a working repository that matches this TeX Live release.";

fn run(mut command: Command, action: &str, limit: Duration, hint: &str) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Cannot start TeX Live process handling: {error}"))?;
    let output = runtime.block_on(async {
        let (mut child, group) = spawn_grouped(&mut command)
            .map_err(|error| format!("Cannot start a TeX Live tool to {action}: {error}"))?;
        let stdout = child.stdout.take().expect("piped TeX Live stdout");
        let stderr = child.stderr.take().expect("piped TeX Live stderr");
        let result = timeout(limit, async {
            let (status, stdout, stderr) =
                tokio::try_join!(child.wait(), read_output(stdout), read_output(stderr))?;
            Ok::<_, io::Error>(Output {
                status,
                stdout,
                stderr,
            })
        })
        .await;
        drop(group);
        if !matches!(result, Ok(Ok(_))) {
            let _ = child.start_kill();
            let _ = timeout(Duration::from_secs(2), child.wait()).await;
        }
        result
            .map_err(|_| format!("TeX Live timed out trying to {action}. {hint}"))?
            .map_err(|error| {
                format!("Cannot read the TeX Live result while trying to {action}: {error}. {hint}")
            })
    })?;
    if !output.status.success() {
        let detail = diagnostic(&output);
        let hint = error_hint(&detail).unwrap_or(hint);
        return Err(format!(
            "Could not {action} ({}). {hint}\n{detail}",
            output.status
        ));
    }
    Ok(output)
}

async fn read_output(input: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if input.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes).await? as u64 > OUTPUT_LIMIT {
        return Err(io::Error::other("TeX Live exceeded its output limit"));
    }
    Ok(bytes)
}

fn diagnostic(output: &Output) -> String {
    [&output.stderr, &output.stdout]
        .into_iter()
        .filter_map(|bytes| {
            let text = String::from_utf8_lossy(bytes);
            let text = text.trim();
            (!text.is_empty()).then(|| {
                text.chars()
                    .filter(|&ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                    .take(1_200)
                    .collect::<String>()
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn error_hint(detail: &str) -> Option<&'static str> {
    let detail = detail.to_ascii_lowercase();
    if [
        "permission denied",
        "not writable",
        "don't have permission",
        "read-only file system",
    ]
    .iter()
    .any(|needle| detail.contains(needle))
    {
        Some(
            "Lustrine does not elevate privileges. Use a TeX Live installation writable by your account, or ask your administrator to install the package outside Lustrine.",
        )
    } else if detail.contains("cross release") || detail.contains("older than remote repository") {
        Some(
            "The configured repository is for a different TeX Live release. Select a matching repository or upgrade TeX Live outside Lustrine.",
        )
    } else if ["no gpg", "verification", "signature", "checksum"]
        .iter()
        .any(|needle| detail.contains(needle))
    {
        Some(
            "TeX Live could not verify the repository or download. Check GnuPG and the repository's signatures and try a working mirror configured in TeX Live.",
        )
    } else if detail.contains("not present in repository") {
        Some("Refresh the repository catalog and select a package that is still available.")
    } else if detail.contains("update --self") {
        Some(
            "TeX Live requires a manager update. Update TeX Live outside Lustrine before installing packages.",
        )
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_distribution_ids() {
        for name in ["2up", "xcolor", "a2ping.universal-darwin", "a_b+c"] {
            assert!(valid_id(name), "{name}");
        }
        for name in [
            "",
            "--help",
            "-xcolor",
            ".hide",
            "../xcolor",
            "x/../y",
            "x..y",
            "x.",
            "x\\y",
            "x:y",
            "x@repo",
            "https://example.test/x",
            "x y",
            "x\ny",
            "x\0y",
            "é",
            "x;id",
        ] {
            assert!(!valid_id(name), "{name:?}");
            assert!(
                install(name, &Repository::fixture())
                    .unwrap_err()
                    .starts_with("Invalid TeX Live package ID")
            );
        }
        assert!(!valid_id(&"x".repeat(129)));
    }

    #[test]
    fn parses_tlmgr_csv_and_keeps_distribution_status() {
        let list = parse_catalog(concat!(
            "zpkg,,0\r\n",
            "a4wide,\"\\\"Wide\\\" a4 layout, with \\LaTeX\",1\n",
            "pgf,\"Create PostScript and PDF graphics in TeX\",0\n",
        ))
        .unwrap();
        assert_eq!(
            list,
            [
                StorePackage {
                    name: "a4wide".into(),
                    description: r#""Wide" a4 layout, with \LaTeX"#.into(),
                    installed: true
                },
                StorePackage {
                    name: "pgf".into(),
                    description: "Create PostScript and PDF graphics in TeX".into(),
                    installed: false
                },
                StorePackage {
                    name: "zpkg".into(),
                    description: String::new(),
                    installed: false
                },
            ]
        );
    }

    #[test]
    fn rejects_invalid_catalog_rows() {
        for text in [
            "",
            "tlmgr: cannot load repository",
            "--flag,,1",
            "a,bogus,0",
            "a,,yes",
            "a,,1\na,,0",
        ] {
            assert!(parse_catalog(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn installed_names_are_discovered_without_tlmgr() {
        let tree = tempfile::tempdir().unwrap();
        let dist = tree.path().join("dist");
        let local = tree.path().join("local");
        fs::create_dir(&dist).unwrap();
        fs::create_dir(&local).unwrap();
        fs::create_dir(local.join("directory.sty")).unwrap();
        for file in [
            dist.join("shared.sty"),
            dist.join("not-a-style.cls"),
            local.join("shared.sty"),
            local.join("my.local.sty"),
        ] {
            fs::write(file, b"").unwrap();
        }
        let expanded = env::join_paths([
            dist.as_path(),
            Path::new("."),
            local.as_path(),
            dist.as_path(),
        ])
        .unwrap();
        assert_eq!(
            sty_names(expanded.to_str().unwrap()).unwrap(),
            BTreeSet::from(["my.local".into(), "shared".into()])
        );
    }

    #[test]
    #[ignore = "requires TeX Live with xcolor, microtype, and hyperref"]
    fn real_package_inventory_uses_the_active_lualatex_tree() {
        let names = installed().unwrap();
        for name in ["xcolor", "microtype", "hyperref"] {
            assert!(
                names.contains(name),
                "missing {name}.sty from the active TeX tree"
            );
        }
    }

    #[test]
    #[ignore = "requires network access and a matching verified TeX Live repository"]
    fn real_package_repository_catalog_is_searchable() {
        let catalog = catalog().unwrap();
        let entries = catalog.packages;
        eprintln!(
            "{} packages, archive release: {:?}",
            entries.len(),
            catalog.source.archive_year()
        );
        let xcolor = entries.iter().find(|entry| entry.name == "xcolor").unwrap();
        assert!(!xcolor.description.is_empty());
        assert!(entries.windows(2).all(|pair| pair[0].name < pair[1].name));
    }

    #[test]
    fn archive_selection_requires_a_local_release_mismatch() {
        assert_eq!(
            mismatched_release(
                "tlmgr: Local TeX Live (2022) is older than remote repository (2026).\nMore details"
            ),
            Some(2022)
        );
        for error in [
            "GPG verification failed",
            "Local TeX Live (2022) is older than remote repository (2022).",
            "Local TeX Live (1900) is older than remote repository (2026).",
            "Local TeX Live (../../2022) is older than remote repository (2026).",
        ] {
            assert_eq!(mismatched_release(error), None, "{error}");
        }
    }

    #[test]
    fn leaves_absolute_kpathsea_syntax_for_expansion_but_omits_relative_paths() {
        let absolute = PathBuf::from("!!/some tree/tex///");
        let input =
            env::join_paths([Path::new("."), Path::new("relative//"), absolute.as_path()]).unwrap();
        let result = absolute_search_paths(input.to_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(env::split_paths(&result).collect::<Vec<_>>(), [absolute]);
        assert_eq!(absolute_search_paths(".").unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn times_out_without_waiting_for_a_child_to_exit_normally() {
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        let error = run(command, "test the timeout", Duration::from_millis(50), "").unwrap_err();
        assert!(error.contains("timed out"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn installation_requires_a_verified_local_database_entry() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = tempfile::tempdir().unwrap();
        let tool = root.path().join("tlmgr");
        fs::write(
            &tool,
            r#"#!/bin/sh
case "$*" in
  '--verify-repo=all info --only-remote --data name,shortdesc,installed')
    printf 'tlmgr: Local TeX Live (2022) is older than remote repository (2026).\n' >&2; exit 1 ;;
  '--verify-repo=all --repository https://ftp.math.utah.edu/pub/tex/historic/systems/texlive/2022/tlnet-final info --only-remote --data name,shortdesc,installed')
    printf 'demo-package,"Test package",0\n' ;;
  '--verify-repo=all --repository https://ftp.math.utah.edu/pub/tex/historic/systems/texlive/2022/tlnet-final install demo-package') : > installed ;;
  '--verify-repo=all install broken-package') exit 0 ;;
  'info --only-installed --data name,installed demo-package')
    test -f installed && printf 'demo-package,1\n' ;;
  'info --only-installed --data name,installed broken-package') exit 0 ;;
  *) printf 'Unexpected arguments: %s\n' "$*" >&2; exit 97 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy(&tool, root.path().join("kpsewhich")).unwrap();
        let tex = TexTools {
            directory: root.path().to_owned(),
            path: "/bin:/usr/bin".into(),
        };
        let catalog = catalog_with(&tex).unwrap();
        assert_eq!(catalog.source.archive_year(), Some(2022));
        assert_eq!(catalog.packages[0].name, "demo-package");
        assert!(!root.path().join("installed").exists());
        assert!(
            install_with(&tex, "demo-package", &Repository::fixture())
                .unwrap_err()
                .contains("installation changed")
        );
        install_with(&tex, "demo-package", &catalog.source).unwrap();
        assert!(root.path().join("installed").exists());
        let repository = Repository {
            directory: tex.directory.clone(),
            archive_year: None,
        };
        assert!(
            install_with(&tex, "broken-package", &repository)
                .unwrap_err()
                .contains("did not confirm")
        );
    }

    #[test]
    fn limits_tool_output() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let error = runtime
            .block_on(read_output(tokio::io::repeat(b'x')))
            .unwrap_err();
        assert!(error.to_string().contains("output limit"));
    }

    #[test]
    fn reports_permission_repository_release_and_signature_failures() {
        for (detail, hint) in [
            (
                "specifically, the directory /texlive/tlpkg/ is not writable.",
                "does not elevate",
            ),
            (
                "Local TeX Live (2022) is older than remote repository (2026).",
                "different TeX Live release",
            ),
            ("tlmgr: No gpg found", "GnuPG"),
            (
                "tlmgr install: package foo not present in repository.",
                "Refresh",
            ),
        ] {
            assert!(error_hint(detail).unwrap().contains(hint));
        }
    }
}

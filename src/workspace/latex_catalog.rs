use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque, btree_map::Entry},
    env,
    fs::{self, File},
    io::Read as _,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, OnceLock},
    thread,
};

use crate::{
    document::{BlockKind, Document},
    engine::is_executable,
};

use super::latex_symbols::{SymbolKind, declarations, literal_inputs};

pub(super) const MAX_NAME_LEN: usize = 128;

type Names = BTreeMap<String, Option<Arc<str>>>;

#[derive(Default)]
pub(super) struct Catalog {
    commands: Names,
    environments: Names,
}

impl Catalog {
    fn insert(&mut self, kind: SymbolKind, name: String, origin: Option<Arc<str>>) {
        let names = match kind {
            SymbolKind::Command | SymbolKind::Primitive => &mut self.commands,
            SymbolKind::Environment => &mut self.environments,
        };
        match names.entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(origin);
            }
            Entry::Occupied(mut entry) if entry.get().is_none() && origin.is_some() => {
                entry.insert(origin);
            }
            _ => {}
        }
    }

    pub(super) fn project(sources: Vec<(String, &'static str)>) -> Self {
        let mut catalog = Self::default();
        for (source, origin) in sources {
            let origin = Arc::<str>::from(origin);
            declarations(&source, true, |kind, name| {
                if name.len() <= MAX_NAME_LEN {
                    catalog.insert(kind, name.to_owned(), Some(origin.clone()));
                }
            });
        }
        catalog
    }

    pub(super) fn names(&self, environment: bool) -> &Names {
        if environment {
            &self.environments
        } else {
            &self.commands
        }
    }
}

pub(super) fn project_sources(document: &Document) -> Vec<(String, &'static str)> {
    document
        .blocks
        .iter()
        .filter(|block| matches!(block.kind, BlockKind::RawLatex | BlockKind::Equation))
        .map(|block| (&block.text, "Document source"))
        .chain([(&document.preamble, "Custom preamble")])
        .filter(|(source, _)| source.contains('\\'))
        .map(|(source, origin)| (source.clone(), origin))
        .collect()
}

#[derive(Clone, Default)]
pub(super) struct InstalledCatalog(Arc<OnceLock<Catalog>>);

impl InstalledCatalog {
    pub(super) fn system() -> Self {
        static INDEX: OnceLock<InstalledCatalog> = OnceLock::new();
        INDEX
            .get_or_init(|| {
                let index = Self::default();
                let result = index.0.clone();
                let _ = thread::Builder::new()
                    .name("latex-completion-index".into())
                    .spawn(move || {
                        if let Some(paths) = installed_paths() {
                            let _ = result.set(index_paths(&paths));
                        }
                    });
                index
            })
            .clone()
    }

    pub(super) fn get(&self) -> Option<&Catalog> {
        self.0.get()
    }
}

fn kpsewhich() -> Option<PathBuf> {
    if let Some(configured) = env::var_os("RTEX_TEXLIVE_BIN") {
        if configured.is_empty() {
            return None;
        }
        let candidate = Path::new(&configured).join("kpsewhich");
        return is_executable(&candidate).then_some(candidate);
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .chain(cfg!(target_os = "macos").then(|| PathBuf::from("/Library/TeX/texbin")))
        .map(|dir| dir.join("kpsewhich"))
        .find(|candidate| is_executable(candidate))
}

fn installed_paths() -> Option<String> {
    // Ask Kpathsea where this installation finds sources; never load a package
    // or feed it the project, even when previews have already been trusted.
    let output = Command::new(kpsewhich()?)
        .args(["--progname=lualatex", "--show-path=tex"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

struct IndexedFile {
    path: PathBuf,
    declarations: Vec<(SymbolKind, String)>,
    inputs: Vec<PathBuf>,
}

impl IndexedFile {
    fn new(path: PathBuf, source: &str) -> Self {
        let mut symbols = Vec::new();
        declarations(source, false, |kind, name| {
            if name.len() <= MAX_NAME_LEN {
                symbols.push((kind, name.to_owned()));
            }
        });
        let mut inputs = Vec::new();
        literal_inputs(source, |name| {
            let mut input = PathBuf::from(name);
            if input
                .components()
                .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
            {
                if input.extension().is_none() {
                    input.set_extension("tex");
                }
                inputs.push(input);
            }
        });
        Self {
            path,
            declarations: symbols,
            inputs,
        }
    }

    fn package(&self) -> Option<&str> {
        (self.path.extension()? == "sty").then_some(())?;
        self.path.file_stem()?.to_str()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
enum Owner {
    #[default]
    Unknown,
    Package(Arc<str>),
    Shared,
}

fn catalog_from_files(files: Vec<IndexedFile>) -> Catalog {
    let mut by_path = HashMap::new();
    let mut by_filename = HashMap::new();
    let mut pending = VecDeque::new();
    let mut owners = vec![Owner::Unknown; files.len()];
    let mut distances = vec![usize::MAX; files.len()];
    for (index, file) in files.iter().enumerate() {
        by_path.insert(file.path.as_path(), index);
        if let Some(name) = file.path.file_name() {
            by_filename
                .entry(name)
                .and_modify(|unique| *unique = None)
                .or_insert(Some(index));
        }
        if let Some(package) = file.package() {
            owners[index] = Owner::Package(Arc::from(package));
            distances[index] = 0;
            pending.push_back(index);
        }
    }
    // Prefer the nearest package that inputs a helper. Other packages can
    // reach that helper transitively through fallback inputs or wrappers.
    while let Some(index) = pending.pop_front() {
        let file = &files[index];
        let owner = owners[index].clone();
        let distance = distances[index] + 1;
        for input in &file.inputs {
            let local = file.path.with_file_name(input);
            let Some(target) = by_path.get(local.as_path()).copied().or_else(|| {
                let filename = input.file_name()?;
                (filename == input.as_os_str()).then_some(())?;
                by_filename.get(filename).copied().flatten()
            }) else {
                continue;
            };
            if distance < distances[target] {
                distances[target] = distance;
                owners[target] = owner.clone();
            } else if distance == distances[target]
                && owners[target] != Owner::Shared
                && owners[target] != owner
            {
                owners[target] = Owner::Shared;
            } else {
                continue;
            }
            pending.push_back(target);
        }
    }

    let mut commands = BTreeMap::new();
    let mut environments = BTreeMap::new();
    let primitives: HashSet<_> = files
        .iter()
        .flat_map(|file| &file.declarations)
        .filter(|(kind, _)| *kind == SymbolKind::Primitive)
        .map(|(_, name)| name.clone())
        .collect();
    for (file, owner) in files.into_iter().zip(owners) {
        let package = match owner {
            Owner::Package(package) => Some(package),
            _ => None,
        };
        for (kind, name) in file.declarations {
            let names = if kind == SymbolKind::Environment {
                &mut environments
            } else {
                &mut commands
            };
            let package_names: &mut BTreeSet<Arc<str>> = names.entry(name).or_default();
            if let Some(package) = &package {
                package_names.insert(package.clone());
            }
        }
    }
    for primitive in primitives {
        if let Some(packages) = commands.get_mut(&primitive) {
            packages.clear();
        }
    }
    Catalog {
        commands: package_labels(commands),
        environments: package_labels(environments),
    }
}

fn package_labels(names: BTreeMap<String, BTreeSet<Arc<str>>>) -> Names {
    names
        .into_iter()
        .map(|(name, packages)| {
            let label = match packages.len() {
                0 | 1 => packages.into_iter().next(),
                _ => Some(Arc::from(
                    packages
                        .iter()
                        .map(AsRef::as_ref)
                        .collect::<Vec<&str>>()
                        .join(", "),
                )),
            };
            (name, label)
        })
        .collect()
}

fn index_paths(search_path: &str) -> Catalog {
    const MAX_ENTRIES: usize = 150_000;
    const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
    let mut indexed = Vec::new();
    let mut visited = HashSet::new();
    let mut files = HashSet::new();
    let mut bytes_read = 0;
    let mut entries = 0;
    'paths: for path in env::split_paths(search_path.trim_end_matches(['\r', '\n'])) {
        let Some(path) = path.to_str() else { continue };
        let path = path.trim_start_matches("!!");
        let recursive = path.ends_with("//");
        let root = Path::new(path.trim_end_matches('/'));
        if !root.is_absolute() {
            continue;
        }
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            if !visited.insert((dir.clone(), recursive)) {
                continue;
            }
            let Ok(children) = fs::read_dir(&dir) else {
                continue;
            };
            let children = children.take(MAX_ENTRIES - entries + 1).collect::<Vec<_>>();
            entries += children.len();
            if entries > MAX_ENTRIES {
                break 'paths;
            }
            let mut children = children.into_iter().flatten().collect::<Vec<_>>();
            children.sort_unstable_by_key(|child| child.file_name());
            for child in children {
                let Ok(kind) = child.file_type() else {
                    continue;
                };
                let path = child.path();
                if kind.is_dir() && recursive {
                    pending.push(path);
                    continue;
                }
                if !kind.is_file()
                    || !matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some(
                            "sty"
                                | "cls"
                                | "tex"
                                | "ltx"
                                | "def"
                                | "cfg"
                                | "clo"
                                | "fd"
                                | "ldf"
                                | "bbx"
                                | "cbx"
                        )
                    )
                    || !files.insert(path.clone())
                {
                    continue;
                }
                let Ok(file) = File::open(&path) else {
                    continue;
                };
                if file
                    .metadata()
                    .is_ok_and(|meta| meta.len() > MAX_SOURCE_BYTES)
                {
                    continue;
                }
                let mut source = Vec::new();
                let budget = MAX_TOTAL_BYTES - bytes_read;
                if file
                    .take(MAX_SOURCE_BYTES.min(budget) + 1)
                    .read_to_end(&mut source)
                    .is_err()
                {
                    continue;
                }
                if source.len() as u64 > budget {
                    break 'paths;
                }
                bytes_read += source.len() as u64;
                if source.len() as u64 <= MAX_SOURCE_BYTES {
                    indexed.push(IndexedFile::new(path, &String::from_utf8_lossy(&source)));
                }
            }
        }
    }
    catalog_from_files(indexed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_installed_package_sources_recursively_without_following_inputs() {
        let tree = tempfile::tempdir().unwrap();
        let packages = tree.path().join("tex/latex");
        fs::create_dir_all(&packages).unwrap();
        fs::write(
            packages.join("sample.sty"),
            r"\NewDocumentCommand{\somePackageCommand}{m}{#1}
              \newenvironment{somePackageEnvironment*}{}{}
              \def\sample@internal{hidden}
              \input{unindexed.txt}
              \input sample.code.tex
              \InputIfFileExists{shared.tex}{}{} % \input{orphan.tex}",
        )
        .unwrap();
        fs::write(packages.join("unindexed.txt"), r"\def\outside{no}").unwrap();
        fs::write(
            packages.join("sample.code.tex"),
            r"\def\someOtherPackageCommand{yes}\input{nested}",
        )
        .unwrap();
        fs::write(
            packages.join("nested.tex"),
            r"\def\nestedCommand{}\input{sample.code.tex}",
        )
        .unwrap();
        fs::write(
            packages.join("other.sty"),
            r"\input{shared.tex}\input{bridge}\def\somePackageCommand{}",
        )
        .unwrap();
        fs::write(packages.join("bridge.tex"), r"\input{sample.code.tex}").unwrap();
        fs::write(packages.join("shared.tex"), r"\def\sharedCommand{}").unwrap();
        fs::write(packages.join("orphan.tex"), r"\def\orphanCommand{}").unwrap();
        let paths = format!("!!{}//", tree.path().display());
        let catalog = index_paths(&paths);
        assert_eq!(
            catalog.commands["somePackageCommand"].as_deref(),
            Some("other, sample")
        );
        for name in ["someOtherPackageCommand", "nestedCommand"] {
            assert_eq!(catalog.commands[name].as_deref(), Some("sample"));
        }
        assert_eq!(
            catalog.environments["somePackageEnvironment*"].as_deref(),
            Some("sample")
        );
        assert!(catalog.commands["sharedCommand"].is_none());
        assert!(catalog.commands["orphanCommand"].is_none());
        assert!(!catalog.commands.contains_key("sample@internal"));
        assert!(!catalog.commands.contains_key("outside"));
        assert!(
            index_paths(&tree.path().display().to_string())
                .commands
                .is_empty()
        );
    }

    #[test]
    #[ignore = "requires TeX Live with expl3, xcolor, booktabs, unicode-math, TikZ, and siunitx"]
    fn installed_tex_catalog_includes_commands_beyond_the_builtin_list() {
        let paths = installed_paths().expect("locate installed TeX Live sources");
        let catalog = index_paths(&paths);
        for (command, package) in [
            ("definecolor", "xcolor"),
            ("toprule", "booktabs"),
            ("tikz", "tikz"),
            ("num", "siunitx"),
        ] {
            let labels = catalog.commands[command].as_deref().expect(command);
            assert!(
                labels.split(", ").any(|name| name == package),
                "{command}: {labels}"
            );
        }
        assert!(catalog.commands["hbox"].is_none());
        assert!(catalog.commands.contains_key("Bbbzero"));
    }
}

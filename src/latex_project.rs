//! Portable LaTeX project companions. Reading a project never runs TeX or
//! extracts an archive onto the user's filesystem.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::Uuid;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

mod assets;
mod graphics;

pub(crate) use assets::read_asset;
mod outline;

use crate::document::{Block, BlockKind, Document, MAX_SOURCE_BYTES, latex_entry};

const MAX_FILES: usize = 4096;
const MAX_PROJECT_BYTES: usize = 24 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 512;
const MAX_DEPTH: usize = 32;
pub(crate) const MAX_BIBTEX_BYTES: usize = 1024 * 1024;
pub(crate) const MANAGED_BIBTEX: &str = "references.bib";
const GENERATED_MAIN: &str = "main.tex";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BibliographyStyle {
    #[default]
    Numeric,
    AuthorYear,
    Alphabetic,
}

impl BibliographyStyle {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn latex_name(self) -> &'static str {
        match self {
            Self::Numeric => "numeric",
            Self::AuthorYear => "authoryear",
            Self::Alphabetic => "alphabetic",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "BundleData")]
pub(crate) struct Bundle {
    main: String,
    files: BTreeMap<String, Contents>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outline: Option<Arc<outline::Outline>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    generated_entry: bool,
    #[serde(skip_serializing_if = "BibliographyStyle::is_default")]
    bibliography_style: BibliographyStyle,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleData {
    main: String,
    files: BTreeMap<String, Contents>,
    #[serde(default)]
    outline: Option<Arc<outline::Outline>>,
    #[serde(default)]
    generated_entry: bool,
    #[serde(default)]
    bibliography_style: BibliographyStyle,
}

impl TryFrom<BundleData> for Bundle {
    type Error = String;

    fn try_from(data: BundleData) -> Result<Self, String> {
        Self::new(
            data.main,
            data.files,
            data.outline,
            data.generated_entry,
            data.bibliography_style,
        )
    }
}

// Only the wire representation is base64. History and compilation share the
// decoded immutable bundle instead of copying assets for every source edit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Contents(Arc<[u8]>);

impl Serialize for Contents {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&base64::display::Base64Display::new(&self.0, &STANDARD))
    }
}

impl<'de> Deserialize<'de> for Contents {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        if encoded.len() > MAX_PROJECT_BYTES.div_ceil(3) * 4 {
            return Err(de::Error::custom("Imported file exceeds 24 MiB."));
        }
        STANDARD
            .decode(encoded)
            .map(|bytes| Self(bytes.into()))
            .map_err(de::Error::custom)
    }
}

impl Bundle {
    fn new(
        main: String,
        files: BTreeMap<String, Contents>,
        outline: Option<Arc<outline::Outline>>,
        generated_entry: bool,
        bibliography_style: BibliographyStyle,
    ) -> Result<Self, String> {
        if !generated_entry && !bibliography_style.is_default() {
            return Err(
                "Bibliography style is set in the source of an imported LaTeX project.".into(),
            );
        }
        if generated_entry && (main != GENERATED_MAIN || outline.is_some() || files.is_empty()) {
            return Err("Invalid generated LaTeX bundle.".into());
        }
        if !is_tex_path(&main) {
            return Err("The LaTeX entry point must be a .tex file.".into());
        }
        if files.len() >= MAX_FILES
            || files.values().map(|file| file.0.len()).sum::<usize>() > MAX_PROJECT_BYTES
        {
            return Err(
                "A LaTeX project can contain at most 4,096 files and 24 MiB of companion files."
                    .into(),
            );
        }
        let mut paths = BTreeMap::new();
        register_path(&main, &mut paths)?;
        for path in files.keys() {
            register_path(path, &mut paths)?;
        }
        if let Some(outline) = &outline
            && (outline.headings.len() > crate::document::MAX_BLOCKS
                || outline.footer.len()
                    + outline
                        .headings
                        .values()
                        .map(|heading| heading.options.len() + heading.title.len())
                        .sum::<usize>()
                    > MAX_SOURCE_BYTES)
        {
            return Err("The imported section metadata exceeds the LaTeX source limit.".into());
        }
        Ok(Self {
            main,
            files,
            outline,
            generated_entry,
            bibliography_style,
        })
    }

    pub(crate) fn same_snapshot(a: &Option<Arc<Self>>, b: &Option<Arc<Self>>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    /// Digest of everything in the bundle that changes the compiled PDF, for
    /// the preview cache key. The outline only drives the sidebar and is excluded.
    pub(crate) fn cache_digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.main.hash(&mut hasher);
        self.generated_entry.hash(&mut hasher);
        self.bibliography_style.latex_name().hash(&mut hasher);
        for (path, contents) in &self.files {
            path.hash(&mut hasher);
            contents.0.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(crate) fn generated_entry(&self) -> bool {
        self.generated_entry
    }

    pub(crate) fn bibliography_style(&self) -> BibliographyStyle {
        self.bibliography_style
    }

    pub(crate) fn with_bibliography_style(
        &self,
        style: BibliographyStyle,
    ) -> Result<Arc<Self>, String> {
        if !self.generated_entry {
            return Err(
                "Bibliography style is set in the source of an imported LaTeX project.".into(),
            );
        }
        Self::new(
            self.main.clone(),
            self.files.clone(),
            self.outline.clone(),
            self.generated_entry,
            style,
        )
        .map(Arc::new)
    }

    pub(crate) fn bibtex_files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files.iter().filter_map(|(path, file)| {
            is_bibtex_path(path).then_some((path.as_str(), file.0.as_ref()))
        })
    }

    pub(crate) fn bibtex_file(&self, path: &str) -> Option<&[u8]> {
        self.files
            .get(path)
            .filter(|_| is_bibtex_path(path))
            .map(|file| file.0.as_ref())
    }

    pub(crate) fn with_bibtex(
        current: Option<&Self>,
        path: String,
        source: String,
    ) -> Result<Arc<Self>, String> {
        if !is_bibtex_path(&path) {
            return Err("Choose a .bib file.".into());
        }
        if source.len() > MAX_BIBTEX_BYTES {
            return Err("BibTeX files edited or added here must be at most 1 MiB.".into());
        }
        let mut files = current.map_or_else(BTreeMap::new, |bundle| bundle.files.clone());
        files.insert(path, Contents(source.into_bytes().into()));
        Self::new(
            current.map_or_else(|| GENERATED_MAIN.into(), |bundle| bundle.main.clone()),
            files,
            current.and_then(|bundle| bundle.outline.clone()),
            current.is_none_or(|bundle| bundle.generated_entry),
            current.map_or_else(BibliographyStyle::default, Self::bibliography_style),
        )
        .map(Arc::new)
    }

    pub(crate) fn main(&self) -> &str {
        &self.main
    }

    pub(crate) fn footer(&self) -> Option<&str> {
        self.outline.as_ref().map(|outline| outline.footer.as_str())
    }

    pub(crate) fn heading(&self, id: Uuid) -> Option<&outline::Heading> {
        self.outline.as_ref()?.headings.get(&id)
    }

    pub(crate) fn stage(&self, root: &Path, source: &str) -> io::Result<()> {
        for (path, bytes) in self.entries(source) {
            let dest = root.join(path);
            fs::create_dir_all(dest.parent().expect("validated relative path"))?;
            File::create_new(dest)?.write_all(bytes)?;
        }
        Ok(())
    }

    pub(crate) fn stage_output_dirs(&self, root: &Path) -> io::Result<()> {
        // TeX writes per-chapter .aux files for \include but doesn't make their parent directories.
        for (path, _) in self.entries("") {
            let parent = Path::new(path).parent().expect("validated relative path");
            fs::create_dir_all(root.join(parent))?;
        }
        Ok(())
    }

    pub(crate) fn write_zip(&self, output: impl Write + Seek, source: &str) -> io::Result<()> {
        let mut zip = ZipWriter::new(output);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (path, bytes) in self.entries(source) {
            zip.start_file(path, options)?;
            zip.write_all(bytes)?;
        }
        zip.finish()?;
        Ok(())
    }

    fn entries<'a>(&'a self, source: &'a str) -> impl Iterator<Item = (&'a str, &'a [u8])> {
        std::iter::once((self.main.as_str(), source.as_bytes())).chain(
            self.files
                .iter()
                .map(|(path, file)| (path.as_str(), file.0.as_ref())),
        )
    }
}

pub(crate) fn import(path: &Path) -> Result<Document, String> {
    let mut snapshot = Snapshot::default();
    if path.is_dir() {
        snapshot.read_folder(path, "")?;
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        snapshot.read_zip(path)?;
    } else {
        return Err("Choose a LaTeX project folder or ZIP archive.".into());
    }
    let mut files = snapshot.files;
    let main = entry_point(&files)?;
    let entry = files.remove(&main).expect("selected entry exists");
    let source = std::str::from_utf8(&entry.0)
        .expect("entry selection checks UTF-8")
        .to_owned();
    let title = path
        .file_name()
        .filter(|_| path.is_dir())
        .or_else(|| path.file_stem())
        .and_then(|name| name.to_str())
        .filter(|name| safe_component(name))
        .or_else(|| Path::new(&main).file_stem().and_then(|stem| stem.to_str()))
        .unwrap_or("Imported project")
        .to_owned();
    let (blocks, outline) = if let Some((blocks, outline)) = outline::project(&source, &files) {
        (blocks, Some(outline))
    } else {
        (
            vec![Block {
                text: source,
                ..Block::new(BlockKind::RawLatex)
            }],
            None,
        )
    };
    let bundle = Arc::new(Bundle::new(
        main,
        files,
        outline.map(Arc::new),
        false,
        BibliographyStyle::default(),
    )?);
    let mut document = Document::new();
    document.title = title;
    document.packages.clear();
    document.blocks = blocks;
    document.latex_project = Some(bundle);
    document.validate()?;
    Ok(document)
}

#[derive(Default)]
struct Snapshot {
    files: BTreeMap<String, Contents>,
    bytes: usize,
    entries: usize,
}

impl Snapshot {
    fn count_entry(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_FILES {
            return Err("A LaTeX project can contain at most 4,096 files and folders.".into());
        }
        Ok(())
    }

    fn add(&mut self, path: String, size: u64, reader: impl Read) -> Result<(), String> {
        // Allow a 2 MiB entry file in addition to the companion-file budget.
        let remaining = MAX_PROJECT_BYTES + MAX_SOURCE_BYTES - self.bytes;
        let too_large = || format!("LaTeX project exceeds the import size limit at {path}.");
        if size > remaining as u64 {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        reader
            .take((remaining + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Could not read {path}: {error}"))?;
        if bytes.len() > remaining {
            return Err(too_large());
        }
        self.bytes += bytes.len();
        match self.files.entry(path) {
            Entry::Vacant(slot) => {
                slot.insert(Contents(bytes.into()));
            }
            Entry::Occupied(slot) => return Err(format!("Duplicate project path: {}", slot.key())),
        }
        Ok(())
    }

    fn read_folder(&mut self, dir: &Path, prefix: &str) -> Result<(), String> {
        let at = |error| format!("Could not read {}: {error}", dir.display());
        for entry in fs::read_dir(dir).map_err(at)? {
            let entry = entry.map_err(at)?;
            self.count_entry()?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| format!("Project path is not UTF-8: {}", entry.path().display()))?;
            if ignored(name) {
                continue;
            }
            let relative = format!("{prefix}{name}");
            check_path(&relative)?;
            let metadata = entry.metadata().map_err(at)?;
            if metadata.is_dir() {
                self.read_folder(&entry.path(), &format!("{relative}/"))?;
            } else if metadata.is_file() {
                self.add(
                    relative,
                    metadata.len(),
                    File::open(entry.path()).map_err(at)?,
                )?;
            } else {
                return Err(format!(
                    "{relative} is not a regular file or directory; links are not imported."
                ));
            }
        }
        Ok(())
    }

    fn read_zip(&mut self, path: &Path) -> Result<(), String> {
        let at = |error| format!("Could not read {}: {error}", path.display());
        let metadata = fs::metadata(path).map_err(at)?;
        if !metadata.is_file() || metadata.len() > MAX_ARCHIVE_BYTES {
            return Err("Choose a regular ZIP file no larger than 64 MiB.".into());
        }
        let archive = File::open(path).map_err(at)?;
        let mut zip =
            ZipArchive::new(archive).map_err(|error| format!("Could not open ZIP: {error}"))?;
        for index in 0..zip.len() {
            self.count_entry()?;
            let raw = zip
                .by_index_raw(index)
                .map_err(|error| format!("Could not read ZIP entry: {error}"))?;
            let name = raw.name().trim_start_matches("./");
            if name.is_empty() && raw.is_dir() {
                continue;
            }
            let name = name.strip_suffix('/').unwrap_or(name);
            check_path(name)?;
            if raw.is_symlink()
                || raw
                    .unix_mode()
                    .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000))
            {
                return Err(format!(
                    "{name} is not a regular ZIP file entry; links are not imported."
                ));
            }
            if raw.is_dir() || name.split('/').any(ignored) {
                continue;
            }
            let name = name.to_owned();
            drop(raw);
            let file = zip
                .by_index(index)
                .map_err(|error| format!("Could not read {name} in ZIP: {error}"))?;
            self.add(name, file.size(), file)?;
        }
        self.strip_zip_wrapper();
        Ok(())
    }

    fn strip_zip_wrapper(&mut self) {
        if let Some((dir, _)) = self
            .files
            .first_key_value()
            .and_then(|(name, _)| name.split_once('/'))
        {
            let prefix = format!("{dir}/");
            if self.files.keys().all(|name| name.starts_with(&prefix)) {
                self.files = std::mem::take(&mut self.files)
                    .into_iter()
                    .map(|(name, contents)| (name[prefix.len()..].to_owned(), contents))
                    .collect();
            }
        }
    }
}

fn entry_point(files: &BTreeMap<String, Contents>) -> Result<String, String> {
    let mut candidates: Vec<_> = files
        .iter()
        .filter_map(|(path, bytes)| {
            if !is_tex_path(path) {
                return None;
            }
            let entry = latex_entry(std::str::from_utf8(&bytes.0).ok()?)?;
            let rank = (
                path.bytes().filter(|&b| b == b'/').count(),
                !path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("main.tex")),
                entry,
            );
            Some((rank, path))
        })
        .collect();
    candidates.sort_by_key(|&(rank, _)| rank);
    let Some(&(rank, main)) = candidates.first() else {
        return Err("No UTF-8 LaTeX entry point was found. The entry needs a \\documentclass or \\begin{document}.".into());
    };
    if let Some(&(_, other)) = candidates
        .get(1)
        .filter(|(other_rank, _)| *other_rank == rank)
    {
        return Err(format!(
            "Multiple LaTeX entry points ({main}, {other}). Name the intended entry main.tex or import a folder or ZIP containing just that project."
        ));
    }
    Ok(main.clone())
}

fn is_bibtex_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bib"))
}

fn is_tex_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
}

fn ignored(name: &str) -> bool {
    matches!(name, ".git" | ".DS_Store" | "__MACOSX")
}

fn check_path(path: &str) -> Result<(), String> {
    if path.len() > MAX_PATH_BYTES
        || path.split('/').count() > MAX_DEPTH
        || !path.split('/').all(safe_component)
    {
        return Err(format!("Unsupported or unsafe project path: {path:?}"));
    }
    Ok(())
}

fn safe_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name.ends_with(['.', ' '])
        || name.contains(|ch: char| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !["COM", "LPT"].into_iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|digit| {
                matches!(
                    digit,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

fn register_path<'a>(
    path: &'a str,
    paths: &mut BTreeMap<String, (&'a str, bool)>,
) -> Result<(), String> {
    check_path(path)?;
    for (prefix, is_dir) in path
        .match_indices('/')
        .map(|(i, _)| (&path[..i], true))
        .chain(std::iter::once((path, false)))
    {
        match paths.entry(prefix.to_lowercase()) {
            Entry::Vacant(slot) => {
                slot.insert((prefix, is_dir));
            }
            Entry::Occupied(slot) if is_dir && slot.get() == &(prefix, true) => (),
            Entry::Occupied(slot) => {
                return Err(format!(
                    "Conflicting project paths: {} and {prefix}",
                    slot.get().0
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export, storage};

    const MAIN: &str = "% !TeX program = lualatex\r\n\\documentclass[12pt]{report}\r\n\\begin{document}\r\n\\input{parts/text}\r\n\\end{document}";
    const BINARY: &[u8] = &[0, 255, 13, 10, 128];

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(
                *name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn projects_active_inputs_and_heading_syntax_into_native_sections() {
        let input = tempfile::tempdir().unwrap();
        let archive = input.path().join("Project.zip");
        let main = br"\documentclass{article}
\input{preamble}
\begin{document}
\input{titlepage}
\input{Sections/first}
\input{Sections/second.tex}
\section*{Afterword}
Last text.
\printbibliography[]
\end{document}";
        let first = br"\section[Short]{Long \& {styled}}
Parent text.
\begin{verbatim}
\section{False heading}
\end{verbatim}
\input{Sections/child}
";
        let child = br"\subsection{Nested}
Nested text.
\subsubsection{Deep}
Deep text.";
        write_zip(
            &archive,
            &[
                ("main.tex", main),
                ("preamble.tex", br"\usepackage{biblatex}"),
                ("titlepage.tex", b"Title material."),
                ("Sections/first.tex", first),
                ("Sections/child.tex", child),
                ("Sections/second.tex", b"\\section{Second}\nSecond text."),
                ("Sections/unused.tex", br"\section{Unused duplicate}"),
            ],
        );
        let mut document = import(&archive).unwrap();
        let headings: Vec<_> = document
            .blocks
            .iter()
            .filter(|b| {
                matches!(
                    b.kind,
                    BlockKind::Heading | BlockKind::Subheading | BlockKind::Subsubheading
                )
            })
            .map(|b| (b.id, b.kind, b.text.clone()))
            .collect();
        assert_eq!(
            headings
                .iter()
                .map(|(_, kind, text)| (*kind, text.as_str()))
                .collect::<Vec<_>>(),
            [
                (BlockKind::Heading, "Long & {styled}"),
                (BlockKind::Subheading, "Nested"),
                (BlockKind::Subsubheading, "Deep"),
                (BlockKind::Heading, "Second"),
                (BlockKind::Heading, "Afterword"),
            ]
        );
        assert!(
            document
                .section_source(None)
                .unwrap()
                .contains(r"\input{titlepage}")
        );
        let parent = document.section_source(Some(headings[0].0)).unwrap();
        assert!(parent.contains("Parent text."));
        assert!(parent.contains("False heading"));
        assert!(!parent.contains("Nested text."));
        let generated = document.generate().source;
        assert!(generated.contains(r"\section[Short]{Long \& {styled}}"));
        assert!(generated.contains(r"\section*{Afterword}"));
        assert!(!generated.contains(r"\input{Sections/"));
        assert!(!generated.contains("Unused duplicate"));
        assert!(
            !document
                .section_source(Some(headings[4].0))
                .unwrap()
                .contains("printbibliography")
        );
        assert!(
            document.replace_section_source(Some(headings[1].0), "\nChanged nested text.\n".into())
        );
        document
            .blocks
            .iter_mut()
            .find(|block| block.id == headings[0].0)
            .unwrap()
            .text = "Renamed & safe".into();
        let path = input.path().join("Saved.lus");
        storage::save_project(&path, &document, false).unwrap();
        let reopened = storage::load_project(&path).unwrap();
        assert_eq!(reopened, document);
        let edited = reopened.generate().source;
        assert!(edited.contains(r"\section[Short]{Renamed \& safe}"));
        assert!(edited.contains("Changed nested text."));
        assert!(edited.ends_with("\\printbibliography[]\n\\end{document}"));
    }

    #[test]
    fn bibliography_style_is_optional_and_survives_edits_and_project_round_trip() {
        let old_json =
            r#"{"main":"main.tex","files":{"references.bib":""},"generated_entry":true}"#;
        let original: Bundle = serde_json::from_str(old_json).unwrap();
        assert_eq!(original.bibliography_style(), BibliographyStyle::Numeric);
        assert_eq!(serde_json::to_string(&original).unwrap(), old_json);
        let styled = original
            .with_bibliography_style(BibliographyStyle::Alphabetic)
            .unwrap();
        let updated = Bundle::with_bibtex(
            Some(&styled),
            MANAGED_BIBTEX.into(),
            "@book{fixture, title={Local Reference}}".into(),
        )
        .unwrap();
        assert_eq!(updated.bibliography_style(), BibliographyStyle::Alphabetic);
        assert_eq!(original.bibtex_file(MANAGED_BIBTEX), Some(&b""[..]));

        let mut document = Document::new();
        document.latex_project = Some(updated);
        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().join("References.lus");
        storage::save_project(&path, &document, false).unwrap();
        assert_eq!(storage::load_project(&path).unwrap(), document);
    }

    #[test]
    fn adding_managed_bibtex_to_an_import_does_not_change_its_source() {
        let input = tempfile::tempdir().unwrap();
        let source = "\\documentclass{article}\n\\begin{document}\n\\section{Start}\nUnchanged.\n\\end{document}\n";
        fs::write(input.path().join("main.tex"), source).unwrap();
        let mut document = import(input.path()).unwrap();
        assert_eq!(document.generate().source, source);
        let bundle = Bundle::with_bibtex(
            document.imported_latex(),
            MANAGED_BIBTEX.into(),
            "@book{fixture, title={Local Reference}}".into(),
        )
        .unwrap();
        assert!(
            bundle
                .with_bibliography_style(BibliographyStyle::AuthorYear)
                .is_err()
        );
        document.latex_project = Some(bundle);
        document.validate().unwrap();
        assert!(document.imported_latex().is_some());
        assert_eq!(document.generate().source, source);
    }

    #[test]
    fn imported_section_source_starts_at_the_first_content_line() {
        let input = tempfile::tempdir().unwrap();
        fs::create_dir(input.path().join("Sections")).unwrap();
        fs::write(
            input.path().join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\n\\input{Sections/first}\n\\end{document}\n",
        )
        .unwrap();
        fs::write(
            input.path().join("Sections/first.tex"),
            "\\section{First}\n\n% note\n\nText.\n\n\\subsection{Nested}\n\nBody.\n",
        )
        .unwrap();
        let mut document = import(input.path()).unwrap();
        let headings: Vec<_> = document
            .blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.kind,
                    BlockKind::Heading | BlockKind::Subheading | BlockKind::Subsubheading
                )
            })
            .map(|block| block.id)
            .collect();
        assert_eq!(headings.len(), 2);
        // The editor starts each section at its first content line, never a
        // blank one, while comment lines and indentation are preserved.
        assert_eq!(
            document.section_source(Some(headings[0])).as_deref(),
            Some("% note\n\nText.\n\n")
        );
        assert_eq!(
            document.section_source(Some(headings[1])).as_deref(),
            Some("Body.\n")
        );
        assert_eq!(
            document.section_source(None).as_deref(),
            Some("\\documentclass{article}\n\\begin{document}\n")
        );
        // Re-submitting the displayed source is a no-op...
        let shown = document.section_source(Some(headings[0])).unwrap();
        assert!(!document.replace_section_source(Some(headings[0]), shown));
        // ...and the untouched import still generates its original source,
        // leading blank lines after headings included.
        assert!(
            document
                .generate()
                .source
                .contains("\\section{First}\n\n% note\n\nText.")
        );
    }

    #[test]
    fn folder_and_wrapped_zip_round_trip_without_access_to_the_original() {
        let input = tempfile::tempdir().unwrap();
        fs::create_dir(input.path().join("parts")).unwrap();
        fs::write(input.path().join("paper.tex"), MAIN).unwrap();
        fs::write(input.path().join("parts/text.tex"), b"Included text").unwrap();
        fs::write(input.path().join("picture.bin"), BINARY).unwrap();
        let bib = b"@book{sample,title={Sample}}";
        fs::write(input.path().join("sources.bib"), bib).unwrap();
        let archive = input.path().join("Overleaf.zip");
        write_zip(
            &archive,
            &[
                ("Overleaf/paper.tex", MAIN.as_bytes()),
                ("Overleaf/parts/text.tex", b"Included text"),
                ("Overleaf/picture.bin", BINARY),
                ("Overleaf/sources.bib", bib),
                ("__MACOSX/._Overleaf", b"ignored"),
            ],
        );
        let from_zip = import(&archive).unwrap();
        fs::remove_file(archive).unwrap();
        let mut document = import(input.path()).unwrap();
        assert_eq!(document.latex_project, from_zip.latex_project);
        assert_eq!(document.generate().source, MAIN);
        assert_eq!(document.section_source(None).as_deref(), Some(MAIN));
        assert!(document.replace_section_source(None, MAIN.replace("12pt", "11pt")));
        drop(input);

        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().join("Portable.lus");
        storage::save_project(&path, &document, false).unwrap();
        let reopened = storage::load_project(&path).unwrap();
        assert_eq!(reopened, document);
        let bundle = reopened.latex_project.as_deref().unwrap();
        assert_eq!(bundle.asset("picture.bin").as_deref(), Some(BINARY));
        assert_eq!(bundle.bibtex_file("sources.bib"), Some(bib.as_slice()));
        assert!(bundle.asset("sources.bib").is_none());
        let source = reopened.generate().source;
        let archive = dest.path().join("Export.zip");
        export::latex_zip(&source, bundle, &archive).unwrap();
        let reimported = import(&archive).unwrap();
        assert_eq!(reimported.generate().source, source);
        assert_eq!(reimported.latex_project.as_deref(), Some(bundle));
        assert!(export::latex_zip(&source, bundle, &archive).is_err());

        let stage = dest.path().join("stage");
        bundle.stage(&stage, &source).unwrap();
        assert_eq!(fs::read(stage.join("picture.bin")).unwrap(), BINARY);
        assert_eq!(
            fs::read(stage.join("parts/text.tex")).unwrap(),
            b"Included text"
        );
    }

    #[test]
    fn entry_selection_ignores_comments_prefers_main_and_rejects_ambiguity() {
        let input = tempfile::tempdir().unwrap();
        let archive = input.path().join("Ambiguous.zip");
        write_zip(
            &archive,
            &[("a.tex", MAIN.as_bytes()), ("b.tex", MAIN.as_bytes())],
        );
        assert!(
            import(&archive)
                .unwrap_err()
                .contains("Multiple LaTeX entry points")
        );
        write_zip(
            &archive,
            &[
                ("a.tex", MAIN.as_bytes()),
                ("main.tex", MAIN.as_bytes()),
                ("parts/main.tex", MAIN.as_bytes()),
            ],
        );
        assert_eq!(
            import(&archive)
                .unwrap()
                .latex_project
                .as_ref()
                .unwrap()
                .main(),
            "main.tex"
        );
        write_zip(
            &archive,
            &[
                ("preamble.tex", br"\documentclass{article}"),
                (
                    "paper.tex",
                    br"\input{preamble}\begin{document}Hello\end{document}",
                ),
            ],
        );
        assert_eq!(
            import(&archive)
                .unwrap()
                .latex_project
                .as_ref()
                .unwrap()
                .main(),
            "paper.tex"
        );
        write_zip(
            &archive,
            &[("main.tex", b"% \\documentclass{article}\nOnly a fragment")],
        );
        assert!(
            import(&archive)
                .unwrap_err()
                .contains("No UTF-8 LaTeX entry point")
        );
    }

    #[test]
    fn rejects_unsafe_or_conflicting_paths_and_oversized_entries() {
        let input = tempfile::tempdir().unwrap();
        let archive = input.path().join("Project.zip");
        for name in [
            "../escape.tex",
            "/absolute.tex",
            "C:/absolute.tex",
            "a\\b.tex",
            "p/../x",
        ] {
            assert!(check_path(name).is_err(), "accepted {name}");
        }
        write_zip(
            &archive,
            &[("main.tex", MAIN.as_bytes()), ("../escape.tex", b"bad")],
        );
        assert!(
            import(&archive)
                .unwrap_err()
                .contains("unsafe project path")
        );
        write_zip(
            &archive,
            &[
                ("main.tex", MAIN.as_bytes()),
                ("Data/a", b"a"),
                ("data/b", b"b"),
            ],
        );
        assert!(
            import(&archive)
                .unwrap_err()
                .contains("Conflicting project paths")
        );
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("main.tex", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(MAIN.as_bytes()).unwrap();
        zip.add_symlink("linked.tex", "../target.tex", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        assert!(
            import(&archive)
                .unwrap_err()
                .contains("links are not imported")
        );
        let mut snapshot = Snapshot::default();
        assert!(
            snapshot
                .add("huge.bin".into(), u64::MAX, io::empty())
                .is_err()
        );

        let invalid = serde_json::json!({"main": "main.tex", "files": {"../outside": "WA=="}});
        assert!(serde_json::from_value::<Bundle>(invalid).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn folder_import_does_not_follow_companion_symlinks() {
        let input = tempfile::tempdir().unwrap();
        fs::write(input.path().join("main.tex"), MAIN).unwrap();
        std::os::unix::fs::symlink("main.tex", input.path().join("link.tex")).unwrap();
        assert!(
            import(input.path())
                .unwrap_err()
                .contains("links are not imported")
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires LuaLaTeX"]
    fn real_lualatex_imported_project_exports_with_relative_inputs() {
        let input = tempfile::tempdir().unwrap();
        fs::create_dir(input.path().join("parts")).unwrap();
        let source = MAIN.replace(r"\input", r"\include");
        fs::write(input.path().join("paper.tex"), source).unwrap();
        fs::write(
            input.path().join("parts/text.tex"),
            b"A page from an included file.",
        )
        .unwrap();
        let document = import(input.path()).unwrap();
        drop(input);
        let dest = tempfile::tempdir().unwrap();
        let path = dest.path().join("Export.pdf");
        export::pdf(
            &document.generate().source,
            document.latex_project.as_deref(),
            &path,
            false,
        )
        .unwrap();
        assert!(fs::read(path).unwrap().starts_with(b"%PDF-"));
    }
}

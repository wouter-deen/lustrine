use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{self, Path, PathBuf},
};

use rusqlite::{Connection, TransactionBehavior, params};
use serde::{
    Deserialize, Serialize,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::document::{Block, Document, MAX_BLOCKS, MAX_SOURCE_BYTES, Mark, Settings};

// Empty managed package maps retain the earlier v2 wire shape. Earlier v2
// builds deny unknown Document fields, so they reject package-bearing projects
// and recovery payloads instead of loading and silently stripping the map.
const PROJECT_VERSION: u64 = 2;
const RECOVERY_VERSION: u64 = 2;
const LEGACY_PROJECT_VERSION: u64 = 1;
const LEGACY_RECOVERY_VERSION: u64 = 1;
const DATABASE_VERSION: i64 = 2;
const DATABASE_FILE: &str = "state.sqlite3";
const RECOVERY_DIR: &str = "recovery";
// Model validation charges each mark's in-memory size against the 2 MiB text
// budget. This leaves ample room for JSON expansion while keeping project and
// recovery document payloads under the same explicit 64 MiB bound.
const MAX_DOCUMENT_JSON: u64 = 64 * 1024 * 1024;
// A title and a native path encoded as a JSON byte array, including delimiters.
const MAX_RECOVERY_HEADER: u64 = 512 * 1024;
const MAX_DOCUMENT_MARKS: usize = MAX_SOURCE_BYTES / std::mem::size_of::<Mark>();

#[derive(Deserialize)]
struct ProjectVersion {
    version: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectEnvelope<T> {
    version: u64,
    document: T,
}

#[derive(Deserialize)]
struct ProjectDocumentBudgetProbe {
    #[serde(rename = "document")]
    _document: DocumentBudgetProbe,
}

struct DocumentBudgetProbe;

impl<'de> Deserialize<'de> for DocumentBudgetProbe {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct DocumentVisitor;

        impl<'de> Visitor<'de> for DocumentVisitor {
            type Value = DocumentBudgetProbe;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a document object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut mark_count = 0;
                while let Some(field) = map.next_key::<String>()? {
                    if field == "blocks" {
                        map.next_value_seed(BlocksBudgetSeed {
                            mark_count: &mut mark_count,
                        })?;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(DocumentBudgetProbe)
            }
        }

        deserializer.deserialize_map(DocumentVisitor)
    }
}

struct BlocksBudgetSeed<'a> {
    mark_count: &'a mut usize,
}

impl<'de> DeserializeSeed<'de> for BlocksBudgetSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct BlocksVisitor<'a> {
            mark_count: &'a mut usize,
        }

        impl<'de> Visitor<'de> for BlocksVisitor<'_> {
            type Value = ();

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bounded block array")
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut count = 0;
                while let Some(()) = sequence.next_element_seed(BlockBudgetSeed {
                    mark_count: &mut *self.mark_count,
                })? {
                    count += 1;
                    if count > MAX_BLOCKS {
                        return Err(de::Error::custom(format_args!(
                            "document exceeds the {MAX_BLOCKS}-block limit"
                        )));
                    }
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(BlocksVisitor {
            mark_count: self.mark_count,
        })
    }
}

struct BlockBudgetSeed<'a> {
    mark_count: &'a mut usize,
}

impl<'de> DeserializeSeed<'de> for BlockBudgetSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct BlockVisitor<'a> {
            mark_count: &'a mut usize,
        }

        impl<'de> Visitor<'de> for BlockVisitor<'_> {
            type Value = ();

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a block object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                while let Some(field) = map.next_key::<String>()? {
                    if field == "marks" {
                        map.next_value_seed(MarksBudgetSeed {
                            mark_count: &mut *self.mark_count,
                        })?;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(())
            }
        }

        deserializer.deserialize_map(BlockVisitor {
            mark_count: self.mark_count,
        })
    }
}

struct MarksBudgetSeed<'a> {
    mark_count: &'a mut usize,
}

impl<'de> DeserializeSeed<'de> for MarksBudgetSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct MarksVisitor<'a> {
            mark_count: &'a mut usize,
        }

        impl<'de> Visitor<'de> for MarksVisitor<'_> {
            type Value = ();

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bounded mark array")
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                while sequence.next_element::<IgnoredAny>()?.is_some() {
                    *self.mark_count += 1;
                    if *self.mark_count > MAX_DOCUMENT_MARKS {
                        return Err(de::Error::custom(format_args!(
                            "document exceeds the {MAX_SOURCE_BYTES}-byte aggregate formatting-mark budget"
                        )));
                    }
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(MarksVisitor {
            mark_count: self.mark_count,
        })
    }
}

// Count only the bounded arrays here; the regular schema decode below remains
// responsible for duplicate keys, unknown fields, and all model values.
fn preflight_project_document(input: &[u8], version: u64) -> Result<(), serde_json::Error> {
    if version == 0 {
        serde_json::from_slice::<DocumentBudgetProbe>(input).map(|_| ())
    } else {
        serde_json::from_slice::<ProjectDocumentBudgetProbe>(input).map(|_| ())
    }
}

fn preflight_recovery_document(input: &[u8]) -> Result<(), serde_json::Error> {
    serde_json::from_slice::<DocumentBudgetProbe>(input).map(|_| ())
}

// Keep the flat v0 fields explicit: serde's flatten is incompatible with
// deny_unknown_fields and routing through Value would discard duplicate keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyProject {
    #[serde(rename = "version")]
    _version: u64,
    id: Uuid,
    title: String,
    author: String,
    settings: Settings,
    preamble: String,
    blocks: Vec<Block>,
}

impl From<LegacyProject> for Document {
    fn from(legacy: LegacyProject) -> Self {
        Self {
            id: legacy.id,
            title: legacy.title,
            author: legacy.author,
            settings: legacy.settings,
            packages: Default::default(),
            preamble: legacy.preamble,
            blocks: legacy.blocks,
        }
    }
}

pub(crate) fn load_project(path: &Path) -> Result<Document, String> {
    read_project(path, true)
}

fn read_project(path: &Path, follow_links: bool) -> Result<Document, String> {
    let (file, _) = open_regular(path, follow_links, MAX_DOCUMENT_JSON, "read project")?;
    let input = read_bounded(file, MAX_DOCUMENT_JSON, path, "read project")?;
    // Probe the version before decoding against a particular document schema.
    let version = serde_json::from_slice::<ProjectVersion>(&input)
        .map_err(|error| at(path, "read project version", error))?
        .version;
    if matches!(version, 0 | LEGACY_PROJECT_VERSION | PROJECT_VERSION) {
        preflight_project_document(&input, version)
            .map_err(|error| at(path, "decode project", error))?;
    }
    let document = match version {
        0 => serde_json::from_slice::<LegacyProject>(&input).map(Document::from),
        LEGACY_PROJECT_VERSION | PROJECT_VERSION => {
            serde_json::from_slice::<ProjectEnvelope<Document>>(&input)
                .map(|project| project.document)
        }
        _ => {
            return Err(at(
                path,
                "load project",
                format_args!("unsupported schema version {version}"),
            ));
        }
    }
    .map_err(|error| at(path, "decode project", error))?;
    validate(path, &document)?;
    Ok(document)
}

/// Compare the on-disk document under the destination directory lock, then publish.
/// `None` for `expected` means create-only. A returned warning means publication
/// succeeded but syncing the directory did not; `Err` means nothing was published.
/// The OS directory lock only coordinates writers that use the same lock.
pub(crate) fn save_checked(
    path: &Path,
    document: &Document,
    expected: Option<&Document>,
) -> Result<Option<String>, String> {
    let path = path::absolute(path).map_err(|error| at(path, "resolve project path", error))?;
    let temporary = stage_project(&path, document)?;
    commit_project(&path, temporary, expected.is_some(), expected)
}

// Unchecked replacement is only available to storage tests.
#[cfg(test)]
pub(crate) fn save_project(path: &Path, document: &Document, replace: bool) -> Result<(), String> {
    let warning = if replace {
        let temporary = stage_project(path, document)?;
        commit_project(path, temporary, true, None)?
    } else {
        save_checked(path, document, None)?
    };
    warning.map_or(Ok(()), Err)
}

fn stage_project(path: &Path, document: &Document) -> Result<NamedTempFile, String> {
    validate(path, document)?;
    stage_file(path, MAX_DOCUMENT_JSON, |writer| {
        serde_json::to_writer_pretty(
            &mut *writer,
            &ProjectEnvelope {
                version: PROJECT_VERSION,
                document,
            },
        )?;
        writer.write_all(b"\n")
    })
}

fn commit_project(
    path: &Path,
    temporary: NamedTempFile,
    replace: bool,
    expected: Option<&Document>,
) -> Result<Option<String>, String> {
    #[cfg(unix)]
    let directory = {
        let parent = file_parent(path)?;
        let directory =
            open_directory(parent).map_err(|error| at(parent, "open save directory", error))?;
        directory
            .lock()
            .map_err(|error| at(parent, "lock save directory", error))?;
        directory
    };
    #[cfg(not(unix))]
    if expected.is_some() {
        return Err(at(
            path,
            "check project for replacement",
            "directory locking is not supported on this platform; use Save As",
        ));
    }
    if let Some(expected) = expected {
        let conflict = |reason: &dyn std::fmt::Display| {
            at(
                path,
                "replace project",
                format_args!("{reason}. Use Save As to save a new copy"),
            )
        };
        let current = read_project(path, false).map_err(|error| conflict(&error))?;
        if &current != expected {
            return Err(conflict(&"the project changed on disk"));
        }
    }
    publish_file(temporary, path, replace)?;
    #[cfg(unix)]
    return Ok(directory
        .sync_all()
        .err()
        .map(|error| at(path, "sync save directory after publishing project", error)));
    #[cfg(not(unix))]
    Ok(None)
}

pub(crate) struct Store {
    database: Connection,
    database_path: PathBuf,
}

pub(crate) struct Recent {
    pub path: PathBuf,
    pub title: String,
}

/// File-backed recovery, independent of the app's SQLite database.
pub(crate) struct RecoveryStore {
    recovery_dir: PathBuf,
}

#[derive(Clone)]
pub(crate) struct Recovery {
    pub id: Uuid,
    pub path: Option<PathBuf>,
    pub title: String,
}

// A snapshot is two JSON lines: the header first, then the document. Keeping them
// in one atomically published file avoids a separate index that could go stale.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryHeader {
    version: u64,
    id: Uuid,
    path: Option<Vec<u8>>,
    title: String,
    revision: u64,
}

impl Store {
    pub(crate) fn open_default() -> Result<Self, String> {
        let root = data_directory()?;
        Self::open(&root)
    }

    pub(crate) fn open(root: &Path) -> Result<Self, String> {
        let root =
            path::absolute(root).map_err(|error| at(root, "resolve data directory", error))?;
        fs::create_dir_all(&root).map_err(|error| at(&root, "create data directory", error))?;
        let database_path = root.join(DATABASE_FILE);
        let mut database = Connection::open(&database_path)
            .map_err(|error| at(&database_path, "open database", error))?;
        migrate(&mut database).map_err(|error| at(&database_path, "migrate database", error))?;
        sync_directory(&root, "sync data directory")?;
        Ok(Self {
            database,
            database_path,
        })
    }

    pub(crate) fn recents(&self) -> Result<Vec<Recent>, String> {
        let error = |error| at(&self.database_path, "list recent projects", error);
        let mut statement = self
            .database
            .prepare("SELECT path, title FROM recent_projects ORDER BY opened_order DESC, path")
            .map_err(error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(error)?;
        rows.map(|row| {
            let (path, title) = row.map_err(error)?;
            let path = decode_path(&path)
                .map_err(|error| at(&self.database_path, "decode recent project path", error))?;
            Ok(Recent { path, title })
        })
        .collect()
    }

    pub(crate) fn record_recent(&self, path: &Path, document: &Document) -> Result<(), String> {
        let path = encode_project_path(path)?;
        self.database.execute(
            "INSERT INTO recent_projects (path, title, opened_order)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(opened_order), 0) + 1 FROM recent_projects))
             ON CONFLICT(path) DO UPDATE SET title = excluded.title, opened_order = excluded.opened_order",
            params![path, document.title],
        ).map_err(|error| at(&self.database_path, "record recent project", error))?;
        Ok(())
    }
}

impl RecoveryStore {
    pub(crate) fn open_default() -> Result<Self, String> {
        Self::open(&data_directory()?)
    }

    /// Open or create the recovery directory beneath the app data root.
    pub(crate) fn open(root: &Path) -> Result<Self, String> {
        let root =
            path::absolute(root).map_err(|error| at(root, "resolve data directory", error))?;
        let recovery_dir = root.join(RECOVERY_DIR);
        fs::create_dir_all(&recovery_dir)
            .map_err(|error| at(&recovery_dir, "create recovery directory", error))?;
        sync_directory(&root, "sync data directory")?;
        Ok(Self { recovery_dir })
    }

    /// Per-entry failures are warnings; document contents are validated on load.
    pub(crate) fn list_recoveries(&self) -> Result<(Vec<Recovery>, Vec<String>), String> {
        list_recoveries(&self.recovery_dir)
    }

    pub(crate) fn write_recovery(
        &self,
        document: &Document,
        path: Option<&Path>,
        revision: u64,
    ) -> Result<(), String> {
        let snapshot = self.recovery_path(document.id);
        validate(&snapshot, document)?;
        let path = path.map(encode_project_path).transpose()?;
        let header = RecoveryHeader {
            version: RECOVERY_VERSION,
            id: document.id,
            path,
            title: document.title.clone(),
            revision,
        };
        let header = serde_json::to_vec(&header)
            .map_err(|error| at(&snapshot, "encode recovery header", error))?;
        let header_size = header.len() as u64 + 1; // including the newline
        check_size(
            header_size,
            MAX_RECOVERY_HEADER,
            &snapshot,
            "write recovery header",
        )?;
        // Revisions are session-local. The serial worker publishes in request order.
        let temporary = stage_file(&snapshot, header_size + MAX_DOCUMENT_JSON, |writer| {
            writer.write_all(&header)?;
            writer.write_all(b"\n")?;
            serde_json::to_writer(&mut *writer, document)?;
            writer.write_all(b"\n")
        })?;
        publish_file(temporary, &snapshot, true)?;
        sync_directory(
            &self.recovery_dir,
            "published recovery, but could not sync directory",
        )
    }

    pub(crate) fn load_recovery(&self, id: Uuid) -> Result<(Document, Option<PathBuf>), String> {
        let snapshot = self.recovery_path(id);
        let (reader, header) = open_recovery(&snapshot, id)?;
        let path = recovery_project_path(&snapshot, &header)?;
        let payload = read_bounded(
            reader,
            MAX_DOCUMENT_JSON,
            &snapshot,
            "read recovery document",
        )?;
        preflight_recovery_document(&payload)
            .map_err(|error| at(&snapshot, "decode recovery document", error))?;
        let document: Document = serde_json::from_slice(&payload)
            .map_err(|error| at(&snapshot, "decode recovery document", error))?;
        if document.id != id || document.title != header.title {
            return Err(at(
                &snapshot,
                "load recovery",
                "document does not match its header",
            ));
        }
        validate(&snapshot, &document)?;
        Ok((document, path))
    }

    /// Call only after an explicit discard or a successful explicit save that
    /// covers the snapshot's changes. Do not clear a newer unsaved revision.
    pub(crate) fn clear_recovery(&self, id: Uuid) -> Result<(), String> {
        let snapshot = self.recovery_path(id);
        match fs::remove_file(&snapshot) {
            Ok(()) => sync_directory(
                &self.recovery_dir,
                "removed recovery, but could not sync directory",
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(at(&snapshot, "remove recovery snapshot", error)),
        }
    }

    fn recovery_path(&self, id: Uuid) -> PathBuf {
        self.recovery_dir.join(format!("{id}.jsonl"))
    }
}

fn migrate(database: &mut Connection) -> Result<(), String> {
    let sqlite_error = |error: rusqlite::Error| error.to_string();
    let tx = database
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    if !(0..=DATABASE_VERSION).contains(&version) {
        return Err(format!("unsupported database schema version {version}"));
    }
    if version < 1 {
        tx.execute_batch(
            "CREATE TABLE recent_projects (
                path BLOB PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                opened_order INTEGER NOT NULL
            );
            CREATE INDEX recent_projects_by_opened_order ON recent_projects (opened_order DESC);
            PRAGMA user_version = 1;",
        )
        .map_err(sqlite_error)?;
    }
    if version < 2 {
        tx.execute_batch(
            "CREATE TABLE settings (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );
            PRAGMA user_version = 2;",
        )
        .map_err(sqlite_error)?;
    }
    tx.commit().map_err(sqlite_error)
}

fn list_recoveries(directory: &Path) -> Result<(Vec<Recovery>, Vec<String>), String> {
    let read_error = |error| at(directory, "list recovery snapshots", error);
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(read_error(error)),
    };
    let mut recoveries = Vec::new();
    let mut warnings = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(read_error(error));
                continue;
            }
        };
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".jsonl")) else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(stem) else {
            continue;
        };
        if stem != id.to_string() {
            continue;
        }
        let snapshot = entry.path();
        let recovery = open_recovery(&snapshot, id).and_then(|(_, header)| {
            Ok(Recovery {
                id,
                path: recovery_project_path(&snapshot, &header)?,
                title: header.title,
            })
        });
        match recovery {
            Ok(recovery) => recoveries.push(recovery),
            Err(error) => warnings.push(error),
        }
    }
    recoveries.sort_unstable_by_key(|recovery| recovery.id);
    warnings.sort_unstable();
    Ok((recoveries, warnings))
}

fn open_recovery(snapshot: &Path, id: Uuid) -> Result<(BufReader<File>, RecoveryHeader), String> {
    let (file, size) = open_regular(
        snapshot,
        false,
        MAX_RECOVERY_HEADER + MAX_DOCUMENT_JSON,
        "open recovery snapshot",
    )?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    (&mut reader)
        .take(MAX_RECOVERY_HEADER + 1)
        .read_until(b'\n', &mut line)
        .map_err(|error| at(snapshot, "read recovery header", error))?;
    let header_size = line.len() as u64;
    check_size(
        header_size,
        MAX_RECOVERY_HEADER,
        snapshot,
        "read recovery header",
    )?;
    if !line.ends_with(b"\n") {
        return Err(at(
            snapshot,
            "read recovery header",
            "missing header terminator",
        ));
    }
    check_size(
        size.saturating_sub(header_size),
        MAX_DOCUMENT_JSON,
        snapshot,
        "read recovery document",
    )?;
    let header: RecoveryHeader = serde_json::from_slice(&line)
        .map_err(|error| at(snapshot, "decode recovery header", error))?;
    if !matches!(header.version, LEGACY_RECOVERY_VERSION | RECOVERY_VERSION) {
        return Err(at(
            snapshot,
            "load recovery",
            format_args!("unsupported schema version {}", header.version),
        ));
    }
    if header.id != id {
        return Err(at(
            snapshot,
            "load recovery",
            "header ID does not match the filename",
        ));
    }
    if size <= header_size {
        return Err(at(
            snapshot,
            "read recovery document",
            "missing document payload",
        ));
    }
    Ok((reader, header))
}

fn recovery_project_path(
    snapshot: &Path,
    header: &RecoveryHeader,
) -> Result<Option<PathBuf>, String> {
    header
        .path
        .as_deref()
        .map(decode_path)
        .transpose()
        .map_err(|error| at(snapshot, "decode recovery project path", error))
}

fn open_regular(
    path: &Path,
    follow_links: bool,
    max_size: u64,
    action: &str,
) -> Result<(File, u64), String> {
    let error = |error| at(path, action, error);
    let metadata = if follow_links {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    if !metadata.map_err(error)?.is_file() {
        return Err(at(path, action, "expected a regular file"));
    }
    let file = open_for_read(path, follow_links).map_err(error)?;
    let metadata = file.metadata().map_err(error)?;
    if !metadata.is_file() {
        return Err(at(path, action, "expected a regular file"));
    }
    check_size(metadata.len(), max_size, path, action)?;
    Ok((file, metadata.len()))
}

fn open_for_read(path: &Path, _follow_links: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // These platforms expose their fcntl flags via OpenOptionsExt; no unsafe
    // open call or additional dependency is needed. Elsewhere the pre/post
    // type checks reject nonregular files but cannot prevent a blocking open
    // if a FIFO is swapped in between the path check and open.
    #[cfg(target_vendor = "apple")]
    let flags = (0x0004, 0x0100); // Darwin O_NONBLOCK, O_NOFOLLOW
    #[cfg(all(target_os = "linux", any(target_arch = "x86", target_arch = "x86_64")))]
    let flags = (0x0800, 0x20000); // Linux x86 O_NONBLOCK, O_NOFOLLOW
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    let flags = (0x0800, 0x8000); // Linux AArch64 O_NONBLOCK, O_NOFOLLOW
    #[cfg(any(
        target_vendor = "apple",
        all(
            target_os = "linux",
            any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let (nonblock, nofollow) = flags;
        options.custom_flags(nonblock | if _follow_links { 0 } else { nofollow });
    }
    options.open(path)
}

fn check_size(size: u64, limit: u64, path: &Path, action: &str) -> Result<(), String> {
    if size > limit {
        return Err(at(
            path,
            action,
            format_args!("file data exceeds the {limit}-byte limit"),
        ));
    }
    Ok(())
}

fn read_bounded(
    reader: impl Read,
    limit: u64,
    path: &Path,
    action: &str,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| at(path, action, error))?;
    check_size(bytes.len() as u64, limit, path, action)?;
    Ok(bytes)
}

fn stage_file(
    destination: &Path,
    limit: u64,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<NamedTempFile, String> {
    let parent = file_parent(destination)?;
    let mut temporary = NamedTempFile::new_in(parent)
        .map_err(|error| at(destination, "create temporary file for", error))?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        write(&mut writer)
            .and_then(|()| writer.flush())
            .map_err(|error| at(destination, "write temporary file for", error))?;
    }
    let size = temporary
        .as_file()
        .metadata()
        .map_err(|error| at(destination, "check temporary file for", error))?
        .len();
    check_size(size, limit, destination, "stage file")?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| at(destination, "sync temporary file for", error))?;
    Ok(temporary)
}

fn publish_file(temporary: NamedTempFile, destination: &Path, replace: bool) -> Result<(), String> {
    if replace {
        temporary.persist(destination)
    } else {
        temporary.persist_noclobber(destination)
    }
    .map(|_| ())
    .map_err(|error| at(destination, "publish file", error.error))
}

#[cfg(unix)]
fn open_directory(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_dir() {
        return Err(io::Error::other("expected a directory"));
    }
    let file = open_for_read(path, true)?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::other("expected a directory"));
    }
    Ok(file)
}

#[cfg(unix)]
fn sync_directory(directory: &Path, action: &str) -> Result<(), String> {
    open_directory(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| at(directory, action, error))
}

#[cfg(not(unix))]
fn sync_directory(_directory: &Path, _action: &str) -> Result<(), String> {
    // The Rust standard library does not expose a portable directory flush.
    Ok(())
}

fn file_parent(path: &Path) -> Result<&Path, String> {
    if path.file_name().is_none() {
        return Err(at(path, "resolve file path", "missing file name"));
    }
    Ok(path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new(".")))
}

fn encode_project_path(path: &Path) -> Result<Vec<u8>, String> {
    let normalized = normalize_project_path(path)?;
    encode_path(&normalized).map_err(|error| at(path, "encode project path", error))
}

fn normalize_project_path(path: &Path) -> Result<PathBuf, String> {
    file_parent(path)?;
    let absolute = path::absolute(path).map_err(|error| at(path, "resolve project path", error))?;
    let parent = file_parent(&absolute)?;
    // Normalize directory aliases without dereferencing the final entry: an atomic
    // save publishes to that entry, not to the target of an existing symlink.
    for ancestor in parent.ancestors() {
        if let Ok(canonical) = ancestor.canonicalize()
            && let Ok(suffix) = absolute.strip_prefix(ancestor)
        {
            return Ok(canonical.join(suffix));
        }
    }
    Ok(absolute)
}

// These paths are app-local, not part of the portable project format. Native code
// units preserve paths that cannot be represented losslessly as JSON strings.
#[cfg(unix)]
fn encode_path(path: &Path) -> Result<Vec<u8>, &'static str> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        return Err("path contains a NUL byte");
    }
    Ok(bytes.to_vec())
}

#[cfg(unix)]
fn decode_path(bytes: &[u8]) -> Result<PathBuf, &'static str> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    if bytes.contains(&0) {
        return Err("path contains a NUL byte");
    }
    check_decoded_path(PathBuf::from(OsStr::from_bytes(bytes)))
}

#[cfg(windows)]
fn encode_path(path: &Path) -> Result<Vec<u8>, &'static str> {
    use std::os::windows::ffi::OsStrExt;
    let mut bytes = Vec::new();
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 {
            return Err("path contains a NUL code unit");
        }
        bytes.extend(unit.to_le_bytes());
    }
    Ok(bytes)
}

#[cfg(windows)]
fn decode_path(bytes: &[u8]) -> Result<PathBuf, &'static str> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("path contains an incomplete UTF-16 code unit");
    }
    let units: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    if units.contains(&0) {
        return Err("path contains a NUL code unit");
    }
    check_decoded_path(PathBuf::from(OsString::from_wide(&units)))
}

fn check_decoded_path(path: PathBuf) -> Result<PathBuf, &'static str> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("expected an absolute project file path");
    }
    Ok(path)
}

fn data_directory() -> Result<PathBuf, String> {
    if let Some(directory) = nonempty_env("LUSTRINE_DATA_DIR") {
        return Ok(directory);
    }
    #[cfg(target_os = "macos")]
    let directory =
        nonempty_env("HOME").map(|home| home.join("Library/Application Support/Lustrine"));
    #[cfg(windows)]
    let directory = nonempty_env("LOCALAPPDATA").map(|local| local.join("Lustrine"));
    #[cfg(not(any(target_os = "macos", windows)))]
    let directory = nonempty_env("XDG_DATA_HOME")
        .filter(|directory| directory.is_absolute())
        .or_else(|| nonempty_env("HOME").map(|home| home.join(".local/share")))
        .map(|local| local.join("lustrine"));
    directory
        .ok_or_else(|| "Could not locate the Lustrine data directory; set LUSTRINE_DATA_DIR".into())
}

fn nonempty_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn validate(path: &Path, document: &Document) -> Result<(), String> {
    document
        .validate()
        .map_err(|error| at(path, "validate document for", error))
}

fn at(path: &Path, action: &str, error: impl std::fmt::Display) -> String {
    format!("Could not {action} '{}': {error}", path.display())
}

#[cfg(test)]
mod tests;

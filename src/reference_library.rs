use std::{fs, io, path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::latex_project::MAX_BIBTEX_BYTES;

const DATABASE_FILE: &str = "references.sqlite3";
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const SIZE_ERROR: &str = "Reference library BibTeX must be at most 1 MiB.";

pub(crate) fn load(root: &Path) -> Result<String, String> {
    let path = root.join(DATABASE_FILE);
    match fs::metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(at(&path, "check for the reference library", error)),
    }

    let database = open(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // An interrupted or rolled-back first write can leave a database without a table.
    let has_table: bool = database
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                            WHERE type = 'table' AND name = 'reference_library')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| at(&path, "read the reference library schema", error))?;
    if !has_table {
        return Ok(String::new());
    }
    read_source(&database, &path)
}

pub(crate) fn replace(root: &Path, expected: &str, updated: &str) -> Result<(), String> {
    if expected.len() > MAX_BIBTEX_BYTES || updated.len() > MAX_BIBTEX_BYTES {
        return Err(SIZE_ERROR.into());
    }

    fs::create_dir_all(root).map_err(|error| at(root, "create the data directory", error))?;
    let path = root.join(DATABASE_FILE);
    let mut database = open(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let transaction = database
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| at(&path, "begin updating the reference library", error))?;
    transaction
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS reference_library (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 source BLOB NOT NULL
             ) STRICT;",
        )
        .map_err(|error| at(&path, "initialize the reference library", error))?;
    if read_source(&transaction, &path)? != expected {
        return Err(
            "The reference library changed since it was loaded. Reload it and retry.".into(),
        );
    }
    transaction
        .execute(
            "INSERT INTO reference_library (id, source) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET source = excluded.source",
            params![updated.as_bytes()],
        )
        .map_err(|error| at(&path, "write the reference library", error))?;
    transaction
        .commit()
        .map_err(|error| at(&path, "commit the reference library update", error))
}

fn open(path: &Path, flags: OpenFlags) -> Result<Connection, String> {
    let database = Connection::open_with_flags(path, flags)
        .map_err(|error| at(path, "open the reference library", error))?;
    database
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(|error| at(path, "set the reference library busy timeout", error))?;
    Ok(database)
}

fn read_source(database: &Connection, path: &Path) -> Result<String, String> {
    // Check the byte length in SQLite before copying the blob into memory.
    let source: Option<Option<Vec<u8>>> = database
        .query_row(
            "SELECT CASE WHEN length(source) <= ?1 THEN source END
             FROM reference_library WHERE id = 1",
            params![MAX_BIBTEX_BYTES as i64],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| at(path, "read the reference library", error))?;
    match source {
        None => Ok(String::new()),
        Some(None) => Err(SIZE_ERROR.into()),
        Some(Some(bytes)) => String::from_utf8(bytes)
            .map_err(|error| at(path, "decode the reference library as UTF-8", error)),
    }
}

fn at(path: &Path, action: &str, error: impl std::fmt::Display) -> String {
    format!("Could not {action} at {}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_load_does_not_create_files() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("data");
        assert_eq!(load(&root).unwrap(), "");
        assert!(!root.exists());

        fs::create_dir(&root).unwrap();
        assert_eq!(load(&root).unwrap(), "");
        assert!(fs::read_dir(&root).unwrap().next().is_none());
    }

    #[test]
    fn preserves_exact_bibtex_source() {
        let root = tempfile::tempdir().unwrap();
        let source = "% keep this comment\r\n@String(j = {Revue})\r\n\r\n\
                      @Preamble{j # { notes}}\r\n\
                      @Article{key, journal = j, title = {Été}}  ";
        replace(root.path(), "", source).unwrap();
        assert_eq!(load(root.path()).unwrap(), source);
        assert!(root.path().join(DATABASE_FILE).is_file());
    }

    #[test]
    fn replace_rejects_stale_source() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert!(replace(root, "missing", "new").is_err());
        assert_eq!(load(root).unwrap(), "");
        replace(root, "", "first").unwrap();
        let expected = load(root).unwrap();
        replace(root, &expected, "second").unwrap();
        let error = replace(root, &expected, "stale").unwrap_err();
        assert!(error.contains("Reload"), "{error}");
        assert_eq!(load(root).unwrap(), "second");
        replace(root, "second", "").unwrap();
        assert_eq!(load(root).unwrap(), "");
    }

    #[test]
    fn concurrent_replacements_allow_only_one_writer() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                start.wait();
                replace(root, "", "first")
            });
            start.wait();
            let second = replace(root, "", "second");
            let first = first.join().unwrap();
            let (winner, error) = match (first, second) {
                (Ok(()), Err(error)) => ("first", error),
                (Err(error), Ok(())) => ("second", error),
                results => panic!("expected one successful replacement: {results:?}"),
            };
            assert!(error.contains("Reload"), "{error}");
            assert_eq!(load(root).unwrap(), winner);
        });
    }

    #[test]
    fn enforces_the_byte_limit() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let mut source = "é".repeat(MAX_BIBTEX_BYTES / 2);
        replace(root, "", &source).unwrap();
        let expected = load(root).unwrap();
        assert_eq!(expected, source);
        source.push('é');
        assert_eq!(replace(root, &expected, &source).unwrap_err(), SIZE_ERROR);
        assert_eq!(load(root).unwrap(), expected);

        let database = Connection::open(root.join(DATABASE_FILE)).unwrap();
        database
            .execute(
                "UPDATE reference_library SET source = ?1 WHERE id = 1",
                params![source.as_bytes()],
            )
            .unwrap();
        assert_eq!(load(root).unwrap_err(), SIZE_ERROR);
    }
}

use super::*;

fn document() -> Document {
    let mut document = Document::example();
    document.title = "Čísla & α".into();
    document.author = "Zoë".into();
    document.preamble = r"\newcommand{\examplename}{Example}".into();
    document
}

#[test]
fn portable_project_round_trips_and_migrates_flat_v0() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("portable.lustrine");
    let document = document();
    let mut flat = serde_json::to_value(&document).unwrap();
    flat.as_object_mut()
        .unwrap()
        .insert("version".into(), 0.into());
    let legacy_bytes = serde_json::to_vec(&flat).unwrap();
    fs::write(&path, &legacy_bytes).unwrap();

    assert_eq!(load_project(&path).unwrap(), document);
    assert_eq!(fs::read(&path).unwrap(), legacy_bytes);
    save_project(&path, &document, true).unwrap();
    let envelope: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(envelope["version"], 1);
    assert_eq!(
        envelope["document"],
        serde_json::to_value(&document).unwrap()
    );
    assert_eq!(load_project(&path).unwrap(), document);
}

#[test]
fn legacy_flat_fields_are_strict_and_do_not_lose_duplicates() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("v0.lustrine");
    let json = serde_json::to_string(&document()).unwrap();
    for (field, expected) in [
        ("\"extra\":true", "unknown field"),
        ("\"title\":\"alternate\"", "duplicate field"),
    ] {
        fs::write(&path, format!("{{\"version\":0,{field},{}", &json[1..])).unwrap();
        let error = load_project(&path).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn malformed_and_unsupported_projects_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("bad.lustrine");
    for (json, expected) in [
        (
            r#"{"version":99,"future":{}}"#,
            "unsupported schema version 99",
        ),
        (r#"{"version":1,"version":1}"#, "duplicate field"),
        (r#"{"version":1,"document":{}}"#, "decode project"),
        (
            r#"{"version":1,"document":null,"unexpected":true}"#,
            "decode project",
        ),
        (r#"{"document":{}}"#, "missing field `version`"),
        ("{", "read project version"),
    ] {
        fs::write(&path, json).unwrap();
        let error = load_project(&path).unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(error.contains("bad.lustrine"), "{error}");
    }

    let mut invalid = document();
    invalid.id = Uuid::nil();
    let json = serde_json::to_vec(&ProjectEnvelope {
        version: 1,
        document: invalid,
    })
    .unwrap();
    fs::write(&path, json).unwrap();
    assert!(
        load_project(&path)
            .unwrap_err()
            .contains("validate document")
    );
}

#[test]
fn save_never_clobbers_without_permission_or_on_failed_write() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing.lustrine");
    let original = document();
    save_project(&path, &original, false).unwrap();
    let original_bytes = fs::read(&path).unwrap();
    let mut edited = original.clone();
    edited.title = "A new title".into();

    assert!(save_project(&path, &edited, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
    assert!(
        stage_file(&path, MAX_DOCUMENT_JSON, |writer| {
            writer.write_all(b"partial project")?;
            Err(io::Error::other("simulated write failure"))
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);

    let mut invalid = edited.clone();
    invalid.blocks[0].id = invalid.id;
    assert!(save_project(&path, &invalid, true).is_err());
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
    save_project(&path, &edited, true).unwrap();
    assert_eq!(load_project(&path).unwrap(), edited);
}

#[test]
fn checked_save_without_baseline_is_create_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("create.lustrine");
    let original = document();
    assert_eq!(save_checked(&path, &original, None).unwrap(), None);
    assert!(save_checked(&path, &Document::new(), None).is_err());
    assert_eq!(load_project(&path).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn checked_save_matches_document_and_rejects_missing_stale_or_symlink_destinations() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("checked.lustrine");
    let original = document();
    let mut edited = original.clone();
    edited.title = "Updated".into();
    assert!(
        save_checked(&path, &edited, Some(&original))
            .unwrap_err()
            .contains("Use Save As")
    );
    assert!(!path.exists());
    save_checked(&path, &original, None).unwrap();

    // A semantic match is enough: harmless changes to the JSON encoding do not conflict.
    let mut flat = serde_json::to_value(&original).unwrap();
    flat.as_object_mut()
        .unwrap()
        .insert("version".into(), 0.into());
    fs::write(&path, serde_json::to_vec(&flat).unwrap()).unwrap();
    assert_eq!(save_checked(&path, &edited, Some(&original)).unwrap(), None);
    assert!(
        save_checked(&path, &original, Some(&original))
            .unwrap_err()
            .contains("changed on disk")
    );
    assert_eq!(load_project(&path).unwrap(), edited);

    let link = directory.path().join("alias.lustrine");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert_eq!(load_project(&link).unwrap(), edited);
    assert!(
        save_checked(&link, &original, Some(&edited))
            .unwrap_err()
            .contains("regular file")
    );
    assert_eq!(fs::read_link(&link).unwrap(), path);
    assert_eq!(load_project(&path).unwrap(), edited);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn checked_save_stages_then_compares_under_the_directory_lock() {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("checked.lustrine");
    let original = document();
    save_checked(&path, &original, None).unwrap();
    let lock = File::open(directory.path()).unwrap();
    lock.lock().unwrap();
    let (result, completed) = mpsc::channel();
    let worker_path = path.clone();
    thread::spawn(move || {
        result
            .send(save_checked(
                &worker_path,
                &Document::new(),
                Some(&original),
            ))
            .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::read_dir(directory.path()).unwrap().count() == 1 {
        assert!(Instant::now() < deadline, "worker never staged the save");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        completed.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    // Publish a competing save while holding the same directory lock.
    let newer = Document::new();
    publish_file(stage_project(&path, &newer).unwrap(), &path, true).unwrap();
    drop(lock);
    let error = completed
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("changed on disk"), "{error}");
    assert_eq!(load_project(&path).unwrap(), newer);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn no_clobber_treats_a_dangling_symlink_as_an_existing_entry() {
    let directory = tempfile::tempdir().unwrap();
    let link = directory.path().join("link.lustrine");
    let target = directory.path().join("missing.lustrine");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let document = document();
    assert!(save_project(&link, &document, false).is_err());
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert!(!target.exists());
    save_project(&link, &document, true).unwrap();
    assert_eq!(load_project(&link).unwrap(), document);
    assert!(!target.exists());
}

#[test]
fn recovery_reopens_without_touching_the_project_and_requires_explicit_clear() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let project = directory.path().join("original.lustrine");
    let saved = document();
    save_project(&project, &saved, false).unwrap();
    let mut edited = saved.clone();
    edited.title = "Unsaved\nchanges".into();
    let untitled = Document::new();
    {
        let store = RecoveryStore::open(&root).unwrap();
        store.write_recovery(&saved, Some(&project), 4).unwrap();
        store.write_recovery(&edited, Some(&project), 5).unwrap();
        store.write_recovery(&untitled, None, 1).unwrap();
        let mut invalid = edited.clone();
        invalid.blocks[0].id = invalid.id;
        assert!(store.write_recovery(&invalid, Some(&project), 6).is_err());
        fs::write(store.recovery_dir.join(".orphaned-temp"), b"partial write").unwrap();
    }
    assert!(!root.join(DATABASE_FILE).exists());
    let store = RecoveryStore::open(&root).unwrap();
    let project_path = normalize_project_path(&project).unwrap();
    let (entries, warnings) = store.list_recoveries().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(entries.len(), 2);
    let entry = entries
        .iter()
        .find(|entry| entry.id == saved.id)
        .unwrap()
        .clone();
    assert_eq!(entry.path.as_ref(), Some(&project_path));
    assert_eq!(entry.title, edited.title);
    let (_, header) = open_recovery(&store.recovery_path(saved.id), saved.id).unwrap();
    assert_eq!(header.revision, 5);
    assert_eq!(
        store.load_recovery(saved.id).unwrap(),
        (edited.clone(), Some(project_path))
    );
    assert_eq!(
        store.load_recovery(untitled.id).unwrap(),
        (untitled.clone(), None)
    );
    assert_eq!(load_project(&project).unwrap(), saved);

    save_project(&project, &edited, true).unwrap();
    assert_eq!(store.list_recoveries().unwrap().0.len(), 2);
    store.clear_recovery(saved.id).unwrap();
    store.clear_recovery(saved.id).unwrap();
    let store = RecoveryStore::open(&root).unwrap();
    assert_eq!(store.list_recoveries().unwrap().0[0].id, untitled.id);
    assert!(store.load_recovery(saved.id).is_err());
}

#[test]
fn recovery_listing_does_not_decode_payload_but_load_rejects_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = RecoveryStore::open(directory.path()).unwrap();
    let document = document();
    store.write_recovery(&document, None, 0).unwrap();
    let snapshot = store.recovery_path(document.id);
    let mut bytes = fs::read(&snapshot).unwrap();
    let header_end = bytes.iter().position(|byte| *byte == b'\n').unwrap();
    bytes.truncate(header_end + 1);
    bytes.extend_from_slice(b"not a document");
    fs::write(&snapshot, &bytes).unwrap();

    let (entries, warnings) = store.list_recoveries().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, document.title);
    assert!(
        store
            .load_recovery(document.id)
            .unwrap_err()
            .contains("decode recovery document")
    );

    fs::write(snapshot, &bytes[..=header_end]).unwrap();
    let (entries, warnings) = store.list_recoveries().unwrap();
    assert!(entries.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("missing document payload"));
}

#[test]
fn recovery_listing_reports_bad_siblings() {
    let directory = tempfile::tempdir().unwrap();
    let store = RecoveryStore::open(directory.path()).unwrap();
    let (empty, warnings) = store.list_recoveries().unwrap();
    assert!(empty.is_empty() && warnings.is_empty());
    let valid = document();
    store.write_recovery(&valid, None, 1).unwrap();
    let bad_header = store.recovery_path(Uuid::new_v4());
    fs::write(&bad_header, b"aborted snapshot\n").unwrap();
    let nonregular = store.recovery_path(Uuid::new_v4());
    fs::create_dir(&nonregular).unwrap();
    let (entries, warnings) = store.list_recoveries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, valid.id);
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains(&*bad_header.to_string_lossy()))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains(&*nonregular.to_string_lossy()))
    );
}

#[test]
fn recovery_can_load_update_and_discard_after_sqlite_is_corrupted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let project = root.join("original.lustrine");
    let original = document();
    let database = Store::open(root).unwrap();
    database.record_recent(&project, &original).unwrap();
    drop(database);
    RecoveryStore::open(root)
        .unwrap()
        .write_recovery(&original, Some(&project), 1)
        .unwrap();

    let database_path = root.join(DATABASE_FILE);
    let corrupt = b"not SQLite";
    fs::write(&database_path, corrupt).unwrap();
    assert!(Store::open(root).is_err());

    let recovery = RecoveryStore::open(root).unwrap();
    let expected_path = normalize_project_path(&project).unwrap();
    let (mut updated, path) = recovery.load_recovery(original.id).unwrap();
    assert_eq!(updated, original);
    assert_eq!(path, Some(expected_path.clone()));
    updated.title = "Updated while SQLite is broken".into();
    recovery
        .write_recovery(&updated, path.as_deref(), 2)
        .unwrap();

    let recovery = RecoveryStore::open(root).unwrap();
    let (entries, warnings) = recovery.list_recoveries().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].title, updated.title);
    assert_eq!(
        recovery.load_recovery(original.id).unwrap(),
        (updated, Some(expected_path))
    );
    recovery.clear_recovery(original.id).unwrap();
    assert!(recovery.list_recoveries().unwrap().0.is_empty());
    assert_eq!(fs::read(&database_path).unwrap(), corrupt);
}

#[test]
fn project_and_recovery_reads_are_bounded() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oversized.lustrine");
    File::create(&path)
        .unwrap()
        .set_len(MAX_DOCUMENT_JSON + 1)
        .unwrap();
    assert!(load_project(&path).unwrap_err().contains("byte limit"));
    assert!(
        read_bounded(&b"abcd"[..], 3, &path, "read project")
            .unwrap_err()
            .contains("byte limit")
    );
    assert!(
        load_project(directory.path())
            .unwrap_err()
            .contains("regular file")
    );

    let store = RecoveryStore::open(directory.path()).unwrap();
    let oversized_header = store.recovery_path(Uuid::new_v4());
    fs::write(
        &oversized_header,
        vec![b' '; MAX_RECOVERY_HEADER as usize + 1],
    )
    .unwrap();
    let document = document();
    store.write_recovery(&document, None, 1).unwrap();
    let oversized_payload = store.recovery_path(document.id);
    let header_len = fs::read(&oversized_payload)
        .unwrap()
        .iter()
        .position(|byte| *byte == b'\n')
        .unwrap() as u64
        + 1;
    OpenOptions::new()
        .write(true)
        .open(&oversized_payload)
        .unwrap()
        .set_len(header_len + MAX_DOCUMENT_JSON + 1)
        .unwrap();
    let (entries, warnings) = store.list_recoveries().unwrap();
    assert!(entries.is_empty());
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings
            .iter()
            .all(|warning| warning.contains("byte limit"))
    );
    assert!(
        store
            .load_recovery(document.id)
            .unwrap_err()
            .contains("byte limit")
    );
}

#[test]
fn heavily_escaped_document_with_maximum_block_count_round_trips() {
    use crate::document::BlockKind;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.lustrine");
    let mut document = Document::new();
    let escaped = "\t\r\n\\\"".repeat(96);
    document.blocks = (0..4096)
        .map(|_| Block {
            text: escaped.clone(),
            ..Block::new(BlockKind::RawLatex)
        })
        .collect();
    save_checked(&path, &document, None).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 2 * 1024 * 1024);
    assert_eq!(load_project(&path).unwrap(), document);
    let store = RecoveryStore::open(directory.path()).unwrap();
    store.write_recovery(&document, Some(&path), 1).unwrap();
    assert_eq!(store.load_recovery(document.id).unwrap().0, document);
}

#[cfg(unix)]
#[test]
fn fifo_reads_fail_without_waiting_for_a_writer() {
    use std::{process::Command, sync::mpsc, thread, time::Duration};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().to_path_buf();
    let path = root.join("pipe.lustrine");
    let store = RecoveryStore::open(&root).unwrap();
    let id = Uuid::new_v4();
    let snapshot = store.recovery_path(id);
    assert!(
        Command::new("mkfifo")
            .args([&path, &snapshot])
            .status()
            .unwrap()
            .success()
    );
    let (results, done) = mpsc::channel();
    thread::spawn(move || {
        let error = load_project(&path).unwrap_err();
        let (entries, warnings) = store.list_recoveries().unwrap();
        results
            .send((
                error,
                entries,
                warnings,
                store.load_recovery(id).unwrap_err(),
            ))
            .unwrap();
    });
    let (project_error, entries, warnings, recovery_error) =
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(project_error.contains("regular file"));
    assert!(recovery_error.contains("regular file"));
    assert!(entries.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("regular file"));
}

#[test]
fn recents_upsert_and_keep_access_order_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let first = root.join("first.lustrine");
    let second = root.join("second.lustrine");
    let mut document = document();
    {
        let store = Store::open(root).unwrap();
        store.record_recent(&first, &document).unwrap();
        store.record_recent(&second, &document).unwrap();
        document.title = "Renamed".into();
        store
            .record_recent(&root.join("./first.lustrine"), &document)
            .unwrap();
    }
    let store = Store::open(root).unwrap();
    let entries = store.recents().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, normalize_project_path(&first).unwrap());
    assert_eq!(entries[0].title, "Renamed");
    assert_eq!(entries[1].path, normalize_project_path(&second).unwrap());
}

#[cfg(unix)]
#[test]
fn app_local_metadata_round_trips_non_utf8_paths_and_rejects_nul() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(OsStr::from_bytes(b"non-utf8-\xff.lustrine"));
    let bad_path = directory.path().join(OsStr::from_bytes(b"nul-\0.lustrine"));
    let database = Store::open(directory.path()).unwrap();
    let recovery = RecoveryStore::open(directory.path()).unwrap();
    let document = document();
    database.record_recent(&path, &document).unwrap();
    recovery.write_recovery(&document, Some(&path), 1).unwrap();
    assert!(database.record_recent(&bad_path, &document).is_err());
    assert!(
        recovery
            .write_recovery(&document, Some(&bad_path), 2)
            .is_err()
    );
    let expected = normalize_project_path(&path).unwrap();
    assert_eq!(database.recents().unwrap()[0].path, expected);
    assert_eq!(
        recovery.load_recovery(document.id).unwrap(),
        (document, Some(expected))
    );
}

#[test]
fn migrates_existing_v1_database_without_losing_recents() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let project = root.join("v1.lustrine");
    {
        let database = Connection::open(root.join(DATABASE_FILE)).unwrap();
        database
            .execute_batch(
                "CREATE TABLE recent_projects (
                path BLOB PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                opened_order INTEGER NOT NULL
            );
            CREATE INDEX recent_projects_by_opened_order ON recent_projects (opened_order DESC);
            PRAGMA user_version = 1;",
            )
            .unwrap();
        database
            .execute(
                "INSERT INTO recent_projects VALUES (?1, 'From v1', 42)",
                [encode_project_path(&project).unwrap()],
            )
            .unwrap();
    }
    let store = Store::open(root).unwrap();
    let version: i64 = store
        .database
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);
    let entries = store.recents().unwrap();
    assert_eq!(entries[0].title, "From v1");
    assert_eq!(entries[0].path, normalize_project_path(&project).unwrap());
    store
        .database
        .execute("INSERT INTO settings VALUES ('test', 'kept')", [])
        .unwrap();
    drop(store);
    let store = Store::open(root).unwrap();
    let value: String = store
        .database
        .query_row("SELECT value FROM settings WHERE key = 'test'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(value, "kept");
}

#[test]
fn failed_migration_rolls_back_and_future_database_is_not_modified() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(DATABASE_FILE);
    let database = Connection::open(&path).unwrap();
    database
        .execute_batch("CREATE TABLE settings (unrelated TEXT);")
        .unwrap();
    assert!(Store::open(directory.path()).is_err());
    let version: i64 = database
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 0);
    let tables: i64 = database
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE name = 'recent_projects'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);

    database.pragma_update(None, "user_version", 3).unwrap();
    let original = fs::read(&path).unwrap();
    let Err(error) = Store::open(directory.path()) else {
        panic!("future database was accepted");
    };
    assert!(
        error.contains("unsupported database schema version 3"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

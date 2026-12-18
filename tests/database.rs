use serde::{Deserialize, Serialize};
use std::io::{Seek, SeekFrom, Write};
use swiftdb::{Database, Error};
use tempfile::tempdir;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct User {
    name: String,
    active: bool,
}

fn user(name: &str) -> User {
    User {
        name: name.into(),
        active: true,
    }
}

fn encryption_key(byte: u8) -> [u8; swiftdb::ENCRYPTION_KEY_SIZE] {
    [byte; swiftdb::ENCRYPTION_KEY_SIZE]
}

#[test]
fn persists_typed_documents_across_reopen() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.swdb");
    let db = Database::open(&path).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);

    let reopened = Database::open(path).unwrap();
    assert_eq!(reopened.get::<User>("user-1").unwrap(), Some(user("Ada")));
}

#[test]
fn database_file_is_exclusively_locked_until_its_last_handle_is_dropped() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("locked.swdb");
    let database = Database::open(&path).unwrap();
    let clone = database.clone();

    assert!(matches!(Database::open(&path), Err(Error::DatabaseLocked)));
    drop(database);
    assert!(matches!(Database::open(&path), Err(Error::DatabaseLocked)));
    drop(clone);
    assert!(Database::open(&path).is_ok());
}

#[cfg(unix)]
#[test]
fn newly_created_database_files_are_not_group_or_world_accessible() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let path = dir.path().join("private.swdb");
    let database = Database::open_encrypted(&path, &encryption_key(0x5a)).unwrap();
    drop(database);

    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
}

#[test]
fn commits_multiple_mutations_atomically() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.swdb");
    let db = Database::open(&path).unwrap();
    db.put("user-1", &user("Ada")).unwrap();

    db.transaction(|tx| {
        let current: Option<User> = tx.get("user-1")?;
        assert_eq!(current, Some(user("Ada")));
        tx.put("user-1", &user("Grace"))?;
        let staged: Option<User> = tx.get("user-1")?;
        assert_eq!(staged, Some(user("Grace")));
        tx.put("user-2", &user("Linus"))?;
        tx.delete("missing")?;
        Ok(())
    })
    .unwrap();
    drop(db);

    let reopened = Database::open(path).unwrap();
    assert_eq!(reopened.get::<User>("user-1").unwrap(), Some(user("Grace")));
    assert_eq!(reopened.get::<User>("user-2").unwrap(), Some(user("Linus")));
    assert_eq!(reopened.get::<User>("missing").unwrap(), None);
}

#[test]
fn closure_error_rolls_back_staged_changes() {
    let dir = tempdir().unwrap();
    let db = Database::open(dir.path().join("test.swdb")).unwrap();
    let result = db.transaction(|tx| {
        tx.put("user-1", &user("Ada"))?;
        Err::<(), _>(Error::InvalidKey)
    });

    assert!(matches!(result, Err(Error::InvalidKey)));
    assert_eq!(db.get::<User>("user-1").unwrap(), None);
}

#[test]
fn delete_reports_existence() {
    let dir = tempdir().unwrap();
    let db = Database::open(dir.path().join("test.swdb")).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    assert!(db.delete("user-1").unwrap());
    assert!(!db.delete("user-1").unwrap());
}

#[test]
fn recovery_discards_an_incomplete_transaction_tail() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.swdb");
    let db = Database::open(&path).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(b"SWF1").unwrap();
    file.flush().unwrap();
    drop(file);

    let reopened = Database::open(&path).unwrap();
    assert_eq!(reopened.get::<User>("user-1").unwrap(), Some(user("Ada")));
    drop(reopened);

    let mut file = std::fs::OpenOptions::new().read(true).open(path).unwrap();
    file.seek(SeekFrom::End(-4)).unwrap();
    let mut tail = [0; 4];
    std::io::Read::read_exact(&mut file, &mut tail).unwrap();
    assert_ne!(&tail, b"SWF1");
}

#[test]
fn reports_complete_frame_corruption_instead_of_silently_discarding_it() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.swdb");
    let db = Database::open(&path).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);

    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x80;
    std::fs::write(&path, bytes).unwrap();
    assert!(matches!(Database::open(path), Err(Error::Corruption(_))));
}

#[test]
fn rejects_empty_keys() {
    let dir = tempdir().unwrap();
    let db = Database::open(dir.path().join("test.swdb")).unwrap();
    assert!(matches!(db.put("", &user("Ada")), Err(Error::InvalidKey)));
}

#[test]
fn collections_isolate_documents_and_support_field_queries() {
    let dir = tempdir().unwrap();
    let db = Database::open(dir.path().join("test.swdb")).unwrap();
    let users = db.collection("users").unwrap();
    let tasks = db.collection("tasks").unwrap();
    users.insert("1", &user("Ada")).unwrap();
    users.insert("2", &user("Grace")).unwrap();
    tasks
        .insert("1", &serde_json::json!({"title": "Ship"}))
        .unwrap();

    assert!(matches!(
        users.insert("1", &user("Duplicate")),
        Err(Error::AlreadyExists { .. })
    ));
    assert_eq!(
        users
            .find_by("active", &serde_json::json!(true))
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        users
            .find_by("name", &serde_json::json!("Ada"))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(users.find_all::<User>().unwrap().len(), 2);
    assert_eq!(tasks.find_all::<serde_json::Value>().unwrap().len(), 1);
    assert_eq!(users.get::<User>("1").unwrap(), Some(user("Ada")));
    assert!(
        users
            .update::<User>("1", |user| {
                user.active = false;
                Ok(())
            })
            .unwrap()
    );
    assert!(!users.update::<User>("missing", |_| Ok(())).unwrap());
    assert_eq!(
        users.get::<User>("1").unwrap(),
        Some(User {
            name: "Ada".into(),
            active: false
        })
    );
}

#[test]
fn cloned_handles_serialize_concurrent_writes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.swdb");
    let database = Database::open(&path).unwrap();
    let mut workers = Vec::new();

    for worker in 0..4 {
        let database = database.clone();
        workers.push(std::thread::spawn(move || {
            let collection = database.collection("items").unwrap();
            for item in 0..10 {
                let id = format!("{worker}-{item}");
                collection
                    .insert(&id, &serde_json::json!({"worker": worker, "item": item}))
                    .unwrap();
            }
        }));
    }

    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(
        database
            .collection("items")
            .unwrap()
            .find_all::<serde_json::Value>()
            .unwrap()
            .len(),
        40
    );
    drop(database);

    let reopened = Database::open(path).unwrap();
    assert_eq!(
        reopened
            .collection("items")
            .unwrap()
            .find_all::<serde_json::Value>()
            .unwrap()
            .len(),
        40
    );
}

#[test]
fn encrypted_database_round_trips_and_rejects_missing_or_wrong_keys() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let secret = b"private-document-value";

    let db = Database::open_encrypted(&path, &key).unwrap();
    assert!(db.is_encrypted().unwrap());
    db.put("private-key", &String::from_utf8_lossy(secret))
        .unwrap();
    drop(db);

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 3);
    assert!(
        !bytes
            .windows(secret.len())
            .any(|window| window == &secret[..])
    );
    assert!(matches!(
        Database::open(&path),
        Err(Error::EncryptionKeyRequired)
    ));
    assert!(matches!(
        Database::open_encrypted(&path, &encryption_key(0xa5)),
        Err(Error::AuthenticationFailed)
    ));

    let reopened = Database::open_encrypted(path, &key).unwrap();
    assert_eq!(
        reopened.get::<String>("private-key").unwrap(),
        Some(String::from_utf8_lossy(secret).into_owned())
    );
}

#[test]
fn encrypted_open_refuses_to_change_an_existing_plaintext_database() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("plaintext.swdb");
    let db = Database::open(&path).unwrap();
    db.put("value", &user("Ada")).unwrap();
    drop(db);
    let original = std::fs::read(&path).unwrap();

    assert!(matches!(
        Database::open_encrypted(&path, &encryption_key(0x5a)),
        Err(Error::EncryptionModeMismatch)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        Database::open(path).unwrap().get::<User>("value").unwrap(),
        Some(user("Ada"))
    );
}

#[test]
fn encrypted_recovery_discards_an_incomplete_transaction_tail() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let db = Database::open_encrypted(&path, &key).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);
    let committed_len = std::fs::metadata(&path).unwrap().len();

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(b"SWE3").unwrap();
    file.flush().unwrap();
    drop(file);

    let reopened = Database::open_encrypted(&path, &key).unwrap();
    assert_eq!(reopened.get::<User>("user-1").unwrap(), Some(user("Ada")));
    assert_eq!(std::fs::metadata(path).unwrap().len(), committed_len);
}

#[test]
fn encrypted_recovery_reuses_the_sequence_after_discarding_an_uncommitted_transaction() {
    const FILE_HEADER_SIZE: usize = 48;
    const FRAME_HEADER_SIZE: usize = 40;

    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let db = Database::open_encrypted(&path, &key).unwrap();
    db.put("discarded", &"incomplete").unwrap();
    drop(db);

    let mut bytes = std::fs::read(&path).unwrap();
    let mut offset = FILE_HEADER_SIZE;
    let mut frames = Vec::new();
    while offset < bytes.len() {
        let ciphertext_len =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let frame_len = FRAME_HEADER_SIZE + ciphertext_len;
        frames.push((offset, frame_len));
        offset += frame_len;
    }
    let (commit_offset, _) = frames.pop().unwrap();
    bytes.truncate(commit_offset);
    std::fs::write(&path, bytes).unwrap();

    let recovered = Database::open_encrypted(&path, &key).unwrap();
    assert_eq!(recovered.get::<String>("discarded").unwrap(), None);
    recovered.put("after-recovery", &"valid").unwrap();
    drop(recovered);

    let reopened = Database::open_encrypted(&path, &key).unwrap();
    assert_eq!(
        reopened.get::<String>("after-recovery").unwrap(),
        Some("valid".to_owned())
    );
    assert_eq!(reopened.get::<String>("discarded").unwrap(), None);
}

#[test]
fn encrypted_recovery_detects_removed_frames() {
    const FILE_HEADER_SIZE: usize = 48;
    const FRAME_HEADER_SIZE: usize = 40;

    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let db = Database::open_encrypted(&path, &key).unwrap();
    db.transaction(|transaction| {
        transaction.put("first", &"one")?;
        transaction.put("second", &"two")?;
        Ok(())
    })
    .unwrap();
    drop(db);

    let mut bytes = std::fs::read(&path).unwrap();
    let mut offset = FILE_HEADER_SIZE;
    let mut frames = Vec::new();
    while offset < bytes.len() {
        let ciphertext_len =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let frame_len = FRAME_HEADER_SIZE + ciphertext_len;
        frames.push((offset, frame_len));
        offset += frame_len;
    }
    assert_eq!(frames.len(), 4);
    let (removed_offset, removed_len) = frames[2];
    bytes.drain(removed_offset..removed_offset + removed_len);
    std::fs::write(&path, bytes).unwrap();

    assert!(matches!(
        Database::open_encrypted(path, &key),
        Err(Error::Corruption(message)) if message.contains("sequence")
    ));
}

#[test]
fn encrypted_recovery_rejects_modified_frames() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let db = Database::open_encrypted(&path, &key).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);

    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x80;
    std::fs::write(&path, bytes).unwrap();

    assert!(matches!(
        Database::open_encrypted(path, &key),
        Err(Error::AuthenticationFailed)
    ));
}

#[test]
fn encrypted_recovery_authenticates_the_frame_sequence_header() {
    const FILE_HEADER_SIZE: usize = 48;
    const SEQUENCE_OFFSET: usize = 8;

    let dir = tempdir().unwrap();
    let path = dir.path().join("encrypted.swdb");
    let key = encryption_key(0x5a);
    let db = Database::open_encrypted(&path, &key).unwrap();
    db.put("user-1", &user("Ada")).unwrap();
    drop(db);

    let mut bytes = std::fs::read(&path).unwrap();
    bytes[FILE_HEADER_SIZE + SEQUENCE_OFFSET] ^= 1;
    std::fs::write(&path, bytes).unwrap();

    assert!(matches!(
        Database::open_encrypted(path, &key),
        Err(Error::AuthenticationFailed)
    ));
}

#[test]
fn plaintext_migration_creates_encrypted_copy_and_preserves_source() {
    let dir = tempdir().unwrap();
    let source_path = dir.path().join("plaintext.swdb");
    let encrypted_path = dir.path().join("encrypted.swdb");
    let db = Database::open(&source_path).unwrap();
    db.put("private-key", &"private-document-value").unwrap();
    drop(db);
    let source_before = std::fs::read(&source_path).unwrap();
    let key = encryption_key(0x5a);

    Database::migrate_to_encrypted(&source_path, &encrypted_path, &key).unwrap();

    assert_eq!(std::fs::read(&source_path).unwrap(), source_before);
    let encrypted_bytes = std::fs::read(&encrypted_path).unwrap();
    assert!(
        !encrypted_bytes
            .windows(b"private-document-value".len())
            .any(|window| window == b"private-document-value")
    );
    assert_eq!(
        Database::open_encrypted(&encrypted_path, &key)
            .unwrap()
            .get::<String>("private-key")
            .unwrap(),
        Some("private-document-value".to_owned())
    );
    assert!(matches!(
        Database::migrate_to_encrypted(&source_path, &encrypted_path, &key),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists
    ));
}

#[test]
fn migration_rejects_a_source_owned_by_an_open_database() {
    let dir = tempdir().unwrap();
    let source_path = dir.path().join("plaintext.swdb");
    let encrypted_path = dir.path().join("encrypted.swdb");
    let database = Database::open(&source_path).unwrap();
    database.put("value", &"stable source").unwrap();

    assert!(matches!(
        Database::migrate_to_encrypted(&source_path, &encrypted_path, &encryption_key(0x5a)),
        Err(Error::DatabaseLocked)
    ));
    assert!(!encrypted_path.exists());
}

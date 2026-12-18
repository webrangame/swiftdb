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

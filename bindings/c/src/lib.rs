#![deny(unsafe_op_in_unsafe_fn)]

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use swiftdb::{Database, ENCRYPTION_KEY_SIZE, Error as DatabaseError, Transaction};
use zeroize::Zeroizing;

const ABI_VERSION: u32 = 1;
const MAX_REQUEST_SIZE: usize = 16 * 1024 * 1024;
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

fn allocate_handle(counter: &AtomicU64) -> Result<u64, &'static str> {
    let mut handle = counter.load(Ordering::Relaxed);
    loop {
        let next = handle
            .checked_add(1)
            .ok_or("database handle space exhausted")?;
        match counter.compare_exchange_weak(handle, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(handle),
            Err(current) => handle = current,
        }
    }
}

#[derive(Default)]
struct Registry {
    handles: HashMap<u64, HandleEntry>,
    paths: HashMap<PathBuf, u64>,
}

struct HandleEntry {
    database: Database,
    path: PathBuf,
    references: usize,
    active_calls: usize,
}

struct ActiveCall {
    handle: u64,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Insert {
        collection: String,
        id: String,
        document: Value,
    },
    Replace {
        collection: String,
        id: String,
        document: Value,
    },
    Update {
        collection: String,
        id: String,
        document: Value,
    },
    Get {
        collection: String,
        id: String,
    },
    Delete {
        collection: String,
        id: String,
    },
    List {
        collection: String,
    },
    Find {
        collection: String,
        field: String,
        value: Value,
    },
    CreateIndex {
        collection: String,
        field: String,
    },
    DropIndex {
        collection: String,
        field: String,
    },
    Transaction {
        operations: Vec<Mutation>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Mutation {
    Insert {
        collection: String,
        id: String,
        document: Value,
    },
    Replace {
        collection: String,
        id: String,
        document: Value,
    },
    Update {
        collection: String,
        id: String,
        document: Value,
    },
    Delete {
        collection: String,
        id: String,
    },
}

/// Return the C ABI contract version.
#[unsafe(no_mangle)]
pub extern "C" fn swiftdb_abi_version() -> u32 {
    ABI_VERSION
}

/// Open a database and return a JSON envelope containing its numeric handle.
///
/// The returned string must be released with `swiftdb_string_free`.
///
/// # Safety
/// `path` must be null or point to a readable, NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_open(path: *const c_char) -> *mut c_char {
    boundary(|| {
        let path = unsafe { read_c_string(path, "path")? };
        open_database(&path, None)
    })
}

/// Open or create an authenticated, encrypted database.
///
/// The key must point to exactly 32 bytes and must remain stable for the
/// lifetime of the call. The caller retains responsibility for key storage.
///
/// # Safety
/// `path` must point to a readable, NUL-terminated UTF-8 C string. `key` must
/// point to `key_len` readable bytes unless `key_len` is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_open_encrypted(
    path: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let path = unsafe { read_c_string(path, "path")? };
        let key = Zeroizing::new(unsafe { read_encryption_key(key, key_len)? });
        open_database(&path, Some(&key[..]))
    })
}

/// Copy a plaintext database to a new encrypted database.
///
/// The destination must not exist. The plaintext source is opened read-only
/// and is never modified.
///
/// # Safety
/// `source` and `destination` must point to readable, NUL-terminated UTF-8 C
/// strings. `key` must point to `key_len` readable bytes unless `key_len` is
/// zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_migrate_to_encrypted(
    source: *const c_char,
    destination: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let source = resolve_path(&unsafe { read_c_string(source, "source")? })?;
        let destination = resolve_path(&unsafe { read_c_string(destination, "destination")? })?;
        let key = Zeroizing::new(unsafe { read_encryption_key(key, key_len)? });
        let registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        if registry.paths.contains_key(&source) || registry.paths.contains_key(&destination) {
            return Err("cannot migrate a database that is already open".to_owned());
        }
        Database::migrate_to_encrypted(&source, &destination, &key[..])
            .map_err(|error| error.to_string())?;
        Ok(Value::Null)
    })
}

/// Create a verified backup of an encrypted database.
///
/// # Safety
/// All string pointers must be null-terminated UTF-8 C strings. `key` must point
/// to exactly `key_len` readable bytes, and `key_len` must be 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_backup_encrypted(
    source: *const c_char,
    backup: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let source = resolve_path(&unsafe { read_c_string(source, "source")? })?;
        let backup = resolve_path(&unsafe { read_c_string(backup, "backup")? })?;
        let key = Zeroizing::new(unsafe { read_encryption_key(key, key_len)? });
        let registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        if registry.paths.contains_key(&source) || registry.paths.contains_key(&backup) {
            return Err("cannot back up or restore an open database".to_owned());
        }
        Database::backup_encrypted(&source, &backup, &key[..])
            .map_err(|error| error.to_string())?;
        Ok(Value::Null)
    })
}

/// Restore an encrypted backup to a new destination.
///
/// # Safety
/// All string pointers must be null-terminated UTF-8 C strings. `key` must point
/// to exactly `key_len` readable bytes, and `key_len` must be 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_restore_encrypted(
    backup: *const c_char,
    destination: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let backup = resolve_path(&unsafe { read_c_string(backup, "backup")? })?;
        let destination = resolve_path(&unsafe { read_c_string(destination, "destination")? })?;
        let key = Zeroizing::new(unsafe { read_encryption_key(key, key_len)? });
        let registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        if registry.paths.contains_key(&backup) || registry.paths.contains_key(&destination) {
            return Err("cannot back up or restore an open database".to_owned());
        }
        Database::restore_encrypted(&backup, &destination, &key[..])
            .map_err(|error| error.to_string())?;
        Ok(Value::Null)
    })
}

/// Re-encrypt an offline database under a new key.
///
/// # Safety
/// All string pointers must be null-terminated UTF-8 C strings. Both key pointers
/// must point to exactly their corresponding key lengths, and both lengths must
/// be 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_rotate_encryption(
    source: *const c_char,
    destination: *const c_char,
    old_key: *const u8,
    old_key_len: usize,
    new_key: *const u8,
    new_key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let source = resolve_path(&unsafe { read_c_string(source, "source")? })?;
        let destination = resolve_path(&unsafe { read_c_string(destination, "destination")? })?;
        let old_key = Zeroizing::new(unsafe { read_encryption_key(old_key, old_key_len)? });
        let new_key = Zeroizing::new(unsafe { read_encryption_key(new_key, new_key_len)? });
        let registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        if registry.paths.contains_key(&source) || registry.paths.contains_key(&destination) {
            return Err("cannot rotate an open database".to_owned());
        }
        Database::rotate_encryption(&source, &destination, &old_key[..], &new_key[..])
            .map_err(|error| error.to_string())?;
        Ok(Value::Null)
    })
}

/// Compact an offline encrypted database.
///
/// # Safety
/// `path` must be a null-terminated UTF-8 C string. `key` must point to exactly
/// `key_len` readable bytes, and `key_len` must be 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_compact_encrypted(
    path: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    boundary(|| {
        let path = resolve_path(&unsafe { read_c_string(path, "path")? })?;
        let key = Zeroizing::new(unsafe { read_encryption_key(key, key_len)? });
        let registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        if registry.paths.contains_key(&path) {
            return Err("cannot compact an open database".to_owned());
        }
        Database::compact_encrypted(&path, &key[..]).map_err(|error| error.to_string())?;
        Ok(Value::Null)
    })
}

fn open_database(path: &str, key: Option<&[u8]>) -> Result<Value, String> {
    let path = resolve_path(path)?;
    let mut registry = registry()
        .lock()
        .map_err(|_| "database handle registry is poisoned".to_owned())?;

    if let Some(handle) = registry.paths.get(&path).copied() {
        let entry = registry
            .handles
            .get_mut(&handle)
            .ok_or_else(|| "database handle registry is inconsistent".to_owned())?;
        if !entry.database.accepts_open_key(key) {
            return Err("database is already open with a different encryption mode or key".into());
        }
        entry.references = entry
            .references
            .checked_add(1)
            .ok_or_else(|| "database handle reference count overflow".to_owned())?;
        return Ok(json!({"handle": handle}));
    }

    let database = match key {
        Some(key) => Database::open_encrypted(&path, key),
        None => Database::open(&path),
    }
    .map_err(|error| error.to_string())?;
    let handle = allocate_handle(&NEXT_HANDLE).map_err(str::to_owned)?;
    registry.paths.insert(path.clone(), handle);
    registry.handles.insert(
        handle,
        HandleEntry {
            database,
            path,
            references: 1,
            active_calls: 0,
        },
    );
    Ok(json!({"handle": handle}))
}

unsafe fn read_encryption_key(
    key: *const u8,
    key_len: usize,
) -> Result<[u8; ENCRYPTION_KEY_SIZE], String> {
    if key_len != ENCRYPTION_KEY_SIZE {
        return Err(format!(
            "encryption key must contain exactly {ENCRYPTION_KEY_SIZE} bytes"
        ));
    }
    if key.is_null() {
        return Err("encryption key must not be null".to_owned());
    }
    let mut copied = [0; ENCRYPTION_KEY_SIZE];
    copied.copy_from_slice(unsafe { std::slice::from_raw_parts(key, key_len) });
    Ok(copied)
}

/// Execute one JSON command against an open database handle.
///
/// Requests and responses are UTF-8 JSON. See `docs/INTEROP.md` for the
/// operation schema and examples.
///
/// # Safety
/// `request_json` must be null or point to a readable, NUL-terminated UTF-8 C
/// string. `handle` must be an open handle returned by `swiftdb_open`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_call(handle: u64, request_json: *const c_char) -> *mut c_char {
    boundary(|| {
        let request_json = unsafe { read_c_string(request_json, "request_json")? };
        if request_json.len() > MAX_REQUEST_SIZE {
            return Err("request exceeds the 16 MiB limit".to_owned());
        }
        let request: Request =
            serde_json::from_str(&request_json).map_err(|error| error.to_string())?;
        let (database, _active_call) = {
            let mut registry = registry()
                .lock()
                .map_err(|_| "database handle registry is poisoned".to_owned())?;
            let entry = registry
                .handles
                .get_mut(&handle)
                .ok_or_else(|| "invalid or closed database handle".to_owned())?;
            if entry.references == 0 {
                return Err("invalid or closed database handle".to_owned());
            }
            entry.active_calls = entry
                .active_calls
                .checked_add(1)
                .ok_or_else(|| "active call count overflow".to_owned())?;
            (entry.database.clone(), ActiveCall { handle })
        };
        execute(&database, request)
    })
}

/// Release one open reference to a database handle.
///
/// The returned string must be released with `swiftdb_string_free`.
///
/// # Safety
/// `handle` must be an open handle returned by `swiftdb_open`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_close(handle: u64) -> *mut c_char {
    boundary(|| {
        let mut registry = registry()
            .lock()
            .map_err(|_| "database handle registry is poisoned".to_owned())?;
        let entry = registry
            .handles
            .get_mut(&handle)
            .ok_or_else(|| "invalid or closed database handle".to_owned())?;
        if entry.references == 0 {
            return Err("invalid or closed database handle".to_owned());
        }
        entry.references -= 1;
        if entry.references == 0 && entry.active_calls == 0 {
            remove_handle(&mut registry, handle)?;
        }
        Ok(Value::Null)
    })
}

/// Free a string returned by this ABI.
///
/// # Safety
/// `value` must be null or a string returned by this library that has not
/// already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swiftdb_string_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

fn execute(database: &Database, request: Request) -> Result<Value, String> {
    match request {
        Request::Insert {
            collection,
            id,
            document,
        } => write_one(
            database,
            Mutation::Insert {
                collection,
                id,
                document,
            },
        ),
        Request::Replace {
            collection,
            id,
            document,
        } => write_one(
            database,
            Mutation::Replace {
                collection,
                id,
                document,
            },
        ),
        Request::Update {
            collection,
            id,
            document,
        } => write_one(
            database,
            Mutation::Update {
                collection,
                id,
                document,
            },
        ),
        Request::Delete { collection, id } => {
            write_one(database, Mutation::Delete { collection, id })
        }
        Request::Get { collection, id } => {
            let collection = database
                .collection(collection)
                .map_err(|error| error.to_string())?;
            let document = collection
                .get::<Value>(&id)
                .map_err(|error| error.to_string())?;
            Ok(json!({"found": document.is_some(), "document": document}))
        }
        Request::List { collection } => {
            let collection = database
                .collection(collection)
                .map_err(|error| error.to_string())?;
            let documents = collection
                .find_all::<Value>()
                .map_err(|error| error.to_string())?;
            Ok(documents
                .into_iter()
                .map(|(id, document)| json!({"id": id, "document": document}))
                .collect())
        }
        Request::Find {
            collection,
            field,
            value,
        } => {
            let collection = database
                .collection(collection)
                .map_err(|error| error.to_string())?;
            let documents = collection
                .find_by(&field, &value)
                .map_err(|error| error.to_string())?;
            Ok(documents
                .into_iter()
                .map(|(id, document)| json!({"id": id, "document": document}))
                .collect())
        }
        Request::CreateIndex { collection, field } => {
            let collection = database
                .collection(collection)
                .map_err(|error| error.to_string())?;
            collection
                .create_index(&field)
                .map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        Request::DropIndex { collection, field } => {
            let collection = database
                .collection(collection)
                .map_err(|error| error.to_string())?;
            collection
                .drop_index(&field)
                .map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        Request::Transaction { operations } => database
            .transaction(|transaction| {
                operations
                    .into_iter()
                    .map(|operation| apply_mutation(database, transaction, operation))
                    .collect::<Result<Vec<_>, _>>()
            })
            .map(Value::Array)
            .map_err(|error| error.to_string()),
    }
}

fn write_one(database: &Database, operation: Mutation) -> Result<Value, String> {
    database
        .transaction(|transaction| apply_mutation(database, transaction, operation))
        .map_err(|error| error.to_string())
}

fn apply_mutation(
    database: &Database,
    transaction: &mut Transaction<'_>,
    operation: Mutation,
) -> Result<Value, DatabaseError> {
    match operation {
        Mutation::Insert {
            collection,
            id,
            document,
        } => {
            database
                .collection(collection)?
                .insert_in(transaction, &id, &document)?;
            Ok(json!({"inserted": true}))
        }
        Mutation::Replace {
            collection,
            id,
            document,
        } => {
            database
                .collection(collection)?
                .replace_in(transaction, &id, &document)?;
            Ok(json!({"stored": true}))
        }
        Mutation::Update {
            collection,
            id,
            document,
        } => {
            let collection = database.collection(collection)?;
            if collection.get_in::<Value>(transaction, &id)?.is_some() {
                collection.replace_in(transaction, &id, &document)?;
                Ok(json!({"updated": true}))
            } else {
                Ok(json!({"updated": false}))
            }
        }
        Mutation::Delete { collection, id } => {
            let deleted = database
                .collection(collection)?
                .delete_in(transaction, &id)?;
            Ok(json!({"deleted": deleted}))
        }
    }
}

fn resolve_path(path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path)
    };
    if absolute.exists() {
        return fs::canonicalize(absolute).map_err(|error| error.to_string());
    }
    let parent = absolute
        .parent()
        .ok_or_else(|| "database path has no parent directory".to_owned())?;
    let file_name = absolute
        .file_name()
        .ok_or_else(|| "database path has no file name".to_owned())?;
    Ok(fs::canonicalize(parent)
        .map_err(|error| error.to_string())?
        .join(file_name))
}

unsafe fn read_c_string(pointer: *const c_char, label: &str) -> Result<String, String> {
    if pointer.is_null() {
        return Err(format!("{label} must not be null"));
    }
    let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|error| format!("{label} must be UTF-8: {error}"))
}

fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

fn remove_handle(registry: &mut Registry, handle: u64) -> Result<(), String> {
    let entry = registry
        .handles
        .remove(&handle)
        .ok_or_else(|| "database handle registry is inconsistent".to_owned())?;
    registry.paths.remove(&entry.path);
    Ok(())
}

impl Drop for ActiveCall {
    fn drop(&mut self) {
        if let Ok(mut registry) = registry().lock() {
            if let Some(entry) = registry.handles.get_mut(&self.handle) {
                entry.active_calls -= 1;
                if entry.references == 0 && entry.active_calls == 0 {
                    let _ = remove_handle(&mut registry, self.handle);
                }
            }
        }
    }
}

fn boundary(operation: impl FnOnce() -> Result<Value, String>) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(operation));
    let envelope = match result {
        Ok(Ok(value)) => json!({"ok": true, "result": value}),
        Ok(Err(error)) => json!({"ok": false, "error": error}),
        Err(_) => json!({"ok": false, "error": "internal panic caught by SwiftDB"}),
    };
    let response = serde_json::to_string(&envelope)
        .unwrap_or_else(|_| r#"{"ok":false,"error":"response encoding failed"}"#.into());
    CString::new(response)
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use tempfile::tempdir;

    unsafe fn take_response(pointer: *mut c_char) -> Value {
        assert!(!pointer.is_null());
        let response: Value =
            serde_json::from_str(unsafe { CStr::from_ptr(pointer) }.to_str().unwrap()).unwrap();
        unsafe { swiftdb_string_free(pointer) };
        response
    }

    unsafe fn call(handle: u64, request: Value) -> Value {
        let request = CString::new(request.to_string()).unwrap();
        let response = unsafe { swiftdb_call(handle, request.as_ptr()) };
        unsafe { take_response(response) }
    }

    fn open(path: &OsStr) -> u64 {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let response = unsafe { take_response(swiftdb_open(path.as_ptr())) };
        assert!(response["ok"].as_bool().unwrap());
        response["result"]["handle"].as_u64().unwrap()
    }

    fn open_encrypted(path: &OsStr, key: &[u8]) -> u64 {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let response = unsafe {
            take_response(swiftdb_open_encrypted(
                path.as_ptr(),
                key.as_ptr(),
                key.len(),
            ))
        };
        assert!(response["ok"].as_bool().unwrap(), "{response}");
        response["result"]["handle"].as_u64().unwrap()
    }

    #[test]
    fn c_abi_supports_open_crud_and_close() {
        assert_eq!(swiftdb_abi_version(), 1);
        let directory = tempdir().unwrap();
        let handle = open(directory.path().join("ffi.swdb").as_os_str());

        assert!(
            unsafe {
                call(
                    handle,
                    json!({
                        "op": "insert",
                        "collection": "users",
                        "id": "u1",
                        "document": {"name": "Ada"}
                    }),
                )
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(
            unsafe {
                call(
                    handle,
                    json!({"op": "get", "collection": "users", "id": "u1"}),
                )
            }["result"],
            json!({"found": true, "document": {"name": "Ada"}})
        );
        assert!(
            unsafe { take_response(swiftdb_close(handle)) }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            !unsafe { call(handle, json!({"op": "list", "collection": "users"})) }["ok"]
                .as_bool()
                .unwrap()
        );
    }

    #[test]
    fn encrypted_open_requires_matching_key_and_supports_crud() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("encrypted.swdb");
        let key = [0x5a; ENCRYPTION_KEY_SIZE];
        let wrong_key = [0xa5; ENCRYPTION_KEY_SIZE];
        let handle = open_encrypted(path.as_os_str(), &key);

        assert!(
            unsafe {
                call(
                    handle,
                    json!({
                        "op": "insert",
                        "collection": "users",
                        "id": "u1",
                        "document": {"name": "Ada"}
                    }),
                )
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            !unsafe {
                take_response(swiftdb_open(
                    CString::new(path.to_str().unwrap()).unwrap().as_ptr(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );

        let wrong_path = CString::new(path.to_str().unwrap()).unwrap();
        assert!(
            !unsafe {
                take_response(swiftdb_open_encrypted(
                    wrong_path.as_ptr(),
                    wrong_key.as_ptr(),
                    wrong_key.len(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(open_encrypted(path.as_os_str(), &key), handle);
        unsafe { take_response(swiftdb_close(handle)) };
        unsafe { take_response(swiftdb_close(handle)) };

        let reopened = open_encrypted(path.as_os_str(), &key);
        assert_eq!(
            unsafe {
                call(
                    reopened,
                    json!({"op": "get", "collection": "users", "id": "u1"}),
                )
            }["result"],
            json!({"found": true, "document": {"name": "Ada"}})
        );
        unsafe { take_response(swiftdb_close(reopened)) };
    }

    #[test]
    fn c_abi_migrates_plaintext_to_a_new_encrypted_file() {
        let directory = tempdir().unwrap();
        let source_path = directory.path().join("source.swdb");
        let destination_path = directory.path().join("encrypted.swdb");
        let source_handle = open(source_path.as_os_str());
        assert!(
            unsafe {
                call(
                    source_handle,
                    json!({
                        "op": "insert",
                        "collection": "users",
                        "id": "u1",
                        "document": {"name": "Ada"}
                    }),
                )
            }["ok"]
                .as_bool()
                .unwrap()
        );
        unsafe { take_response(swiftdb_close(source_handle)) };
        let source_bytes = std::fs::read(&source_path).unwrap();
        let source = CString::new(source_path.to_str().unwrap()).unwrap();
        let destination = CString::new(destination_path.to_str().unwrap()).unwrap();
        let key = [0x5a; ENCRYPTION_KEY_SIZE];
        let response = unsafe {
            take_response(swiftdb_migrate_to_encrypted(
                source.as_ptr(),
                destination.as_ptr(),
                key.as_ptr(),
                key.len(),
            ))
        };
        assert!(response["ok"].as_bool().unwrap(), "{response}");
        assert_eq!(std::fs::read(&source_path).unwrap(), source_bytes);

        let encrypted_handle = open_encrypted(destination_path.as_os_str(), &key);
        assert_eq!(
            unsafe {
                call(
                    encrypted_handle,
                    json!({"op": "get", "collection": "users", "id": "u1"}),
                )
            }["result"],
            json!({"found": true, "document": {"name": "Ada"}})
        );
        unsafe { take_response(swiftdb_close(encrypted_handle)) };
    }

    #[test]
    fn repeated_open_shares_handle_and_transactions_rollback_on_error() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("ffi.swdb");
        let handle = open(path.as_os_str());
        assert_eq!(open(path.as_os_str()), handle);

        let response = unsafe {
            call(
                handle,
                json!({
                    "op": "transaction",
                    "operations": [
                        {"op": "insert", "collection": "users", "id": "u1", "document": {"name": "Ada"}},
                        {"op": "insert", "collection": "users", "id": "u1", "document": {"name": "duplicate"}}
                    ]
                }),
            )
        };
        assert!(!response["ok"].as_bool().unwrap());
        assert!(
            !unsafe {
                call(
                    handle,
                    json!({"op": "get", "collection": "users", "id": "u1"}),
                )
            }["result"]["found"]
                .as_bool()
                .unwrap()
        );

        unsafe { take_response(swiftdb_close(handle)) };
        assert!(
            unsafe { call(handle, json!({"op": "list", "collection": "users"})) }["ok"]
                .as_bool()
                .unwrap()
        );
        unsafe { take_response(swiftdb_close(handle)) };
        assert!(
            !unsafe { take_response(swiftdb_close(handle)) }["ok"]
                .as_bool()
                .unwrap()
        );
    }

    #[test]
    fn closing_during_a_call_does_not_open_a_second_database_instance() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("ffi.swdb");
        let handle = open(path.as_os_str());
        let active_call = {
            let mut registry = registry().lock().unwrap();
            registry.handles.get_mut(&handle).unwrap().active_calls += 1;
            ActiveCall { handle }
        };

        assert!(
            unsafe { take_response(swiftdb_close(handle)) }["ok"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(open(path.as_os_str()), handle);
        drop(active_call);
        assert!(
            unsafe { call(handle, json!({"op": "list", "collection": "users"})) }["ok"]
                .as_bool()
                .unwrap()
        );
        unsafe { take_response(swiftdb_close(handle)) };
    }

    #[test]
    fn c_abi_supports_indexes_backup_rotation_restore_and_compaction() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("source.swdb");
        let backup = directory.path().join("backup.swdb");
        let rotated = directory.path().join("rotated.swdb");
        let restored = directory.path().join("restored.swdb");
        let old_key = [0x41; ENCRYPTION_KEY_SIZE];
        let new_key = [0x42; ENCRYPTION_KEY_SIZE];

        let handle = open_encrypted(source.as_os_str(), &old_key);
        assert!(
            unsafe {
                call(
                    handle,
                    json!({
                        "op": "insert",
                        "collection": "users",
                        "id": "u1",
                        "document": {"name": "Ada"}
                    }),
                )
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            unsafe {
                call(
                    handle,
                    json!({"op": "create_index", "collection": "users", "field": "name"}),
                )
            }["ok"]
                .as_bool()
                .unwrap()
        );
        unsafe { take_response(swiftdb_close(handle)) };

        let source_c = CString::new(source.to_str().unwrap()).unwrap();
        let backup_c = CString::new(backup.to_str().unwrap()).unwrap();
        let rotated_c = CString::new(rotated.to_str().unwrap()).unwrap();
        let restored_c = CString::new(restored.to_str().unwrap()).unwrap();
        let old_key_ptr = old_key.as_ptr();
        let new_key_ptr = new_key.as_ptr();

        assert!(
            unsafe {
                take_response(swiftdb_backup_encrypted(
                    source_c.as_ptr(),
                    backup_c.as_ptr(),
                    old_key_ptr,
                    old_key.len(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            unsafe {
                take_response(swiftdb_rotate_encryption(
                    source_c.as_ptr(),
                    rotated_c.as_ptr(),
                    old_key_ptr,
                    old_key.len(),
                    new_key_ptr,
                    new_key.len(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            unsafe {
                take_response(swiftdb_restore_encrypted(
                    backup_c.as_ptr(),
                    restored_c.as_ptr(),
                    old_key_ptr,
                    old_key.len(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );
        assert!(
            unsafe {
                take_response(swiftdb_compact_encrypted(
                    rotated_c.as_ptr(),
                    new_key_ptr,
                    new_key.len(),
                ))
            }["ok"]
                .as_bool()
                .unwrap()
        );
    }

    #[test]
    fn null_arguments_return_json_errors() {
        let response = unsafe { take_response(swiftdb_open(ptr::null())) };
        assert!(!response["ok"].as_bool().unwrap());
    }

    #[test]
    fn handle_allocator_reports_exhaustion_without_wrapping() {
        let counter = AtomicU64::new(u64::MAX - 1);
        assert_eq!(allocate_handle(&counter), Ok(u64::MAX - 1));
        assert_eq!(
            allocate_handle(&counter),
            Err("database handle space exhausted")
        );
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }
}

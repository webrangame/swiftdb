//! A small embedded JSON document database.
//!
//! Formats v1-v3 are append-only transaction logs. Plaintext compaction writes
//! a fixed-page v4 copy-on-write B+Tree; encrypted databases remain in v2/v3.
//! A database file is exclusively locked while open.

#![forbid(unsafe_code)]

mod encryption;
mod page_tree;
mod storage;

use encryption::{EncryptionContext, EncryptionKey};
use fs2::FileExt;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;

pub use encryption::ENCRYPTION_KEY_SIZE;
pub use storage::{FORMAT_VERSION, MAX_FRAME_SIZE};

#[derive(Debug, Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database file is corrupt: {0}")]
    Corruption(String),
    #[error("record exceeds the maximum supported frame size")]
    RecordTooLarge,
    #[error("database format version {found} is not supported (supported: {supported})")]
    UnsupportedVersion { found: u16, supported: u16 },
    #[error("database is encrypted; provide its 32-byte encryption key")]
    EncryptionKeyRequired,
    #[error("database is plaintext; open it without encryption or migrate it to an encrypted copy")]
    EncryptionModeMismatch,
    #[error("database authentication failed; the key is incorrect or the file was modified")]
    AuthenticationFailed,
    #[error("encryption key must contain exactly 32 bytes")]
    InvalidEncryptionKeyLength,
    #[error("secure random number generation failed: {0}")]
    RandomnessUnavailable(String),
    #[error("database encryption failed")]
    EncryptionFailed,
    #[error("document key must contain between 1 and 1,048,576 bytes")]
    InvalidKey,
    #[error("document '{id}' already exists in collection '{collection}'")]
    AlreadyExists { collection: String, id: String },
    #[error("document JSON encoding failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database handle is unusable after a failed write; reopen it")]
    Poisoned,
    #[error("database file is already open by another database instance")]
    DatabaseLocked,
    #[error("database lock was poisoned")]
    LockPoisoned,
}

pub type Result<T> = std::result::Result<T, Error>;

static MIGRATION_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const INDEX_METADATA_PREFIX: &str = "\0swiftdb:index:";

#[derive(Clone)]
pub struct Database {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    file: File,
    documents: BTreeMap<String, Value>,
    next_transaction_id: u64,
    encryption: Option<EncryptionContext>,
    page_tree_state: Option<page_tree::State>,
    index_fields: BTreeSet<(String, String)>,
    index_metadata: BTreeMap<String, Value>,
    indexes: BTreeMap<(String, String, String), BTreeSet<String>>,
    poisoned: bool,
}

impl Database {
    /// Open an existing database or create a new one at `path`.
    ///
    /// Do not open the same path through independent `Database` instances or
    /// access it from another process. The file is exclusively locked until
    /// this database and all its clones are dropped.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = open_database_file(path.as_ref(), false)?;
        Self::from_file(file, None, true)
    }

    /// Open or create an authenticated, encrypted database.
    ///
    /// The caller must provide the same uniformly random 32-byte key every
    /// time this database is opened. SwiftDB does not store or derive the key.
    pub fn open_encrypted(path: impl AsRef<Path>, key: &[u8]) -> Result<Self> {
        let key = EncryptionKey::from_bytes(key)?;
        let file = open_database_file(path.as_ref(), false)?;
        Self::from_file(file, Some(key), true)
    }

    /// Copy a plaintext database into a new encrypted database.
    ///
    /// The source is opened read-only and is never modified. The destination
    /// must not already exist. The copy is built beside the destination and
    /// published only after it is complete and synced.
    pub fn migrate_to_encrypted(
        source_path: impl AsRef<Path>,
        encrypted_path: impl AsRef<Path>,
        key: &[u8],
    ) -> Result<()> {
        let key = EncryptionKey::from_bytes(key)?;
        let source_file = open_database_file(source_path.as_ref(), false)?;
        let source = Self::from_file(source_file, None, false)?;
        let documents = source.snapshot_for_rewrite()?;

        let destination_path = encrypted_path.as_ref();
        if destination_path.exists() {
            return Err(Error::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
        }

        let parent = destination_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = destination_path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination path has no file name",
            )
        })?;
        let temp_name = format!(
            ".{}.swiftdb-migration-{}-{}",
            file_name.to_string_lossy(),
            std::process::id(),
            MIGRATION_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let temp_path = parent.join(temp_name);

        let result = (|| {
            let destination_file = open_database_file(&temp_path, true)?;
            let destination = Self::from_file(destination_file, Some(key), true)?;
            destination.transaction(|transaction| {
                for (document_key, value) in documents {
                    transaction.put_value(document_key, value)?;
                }
                Ok(())
            })?;
            drop(destination);
            fs::hard_link(&temp_path, destination_path)?;
            fs::remove_file(&temp_path)?;
            sync_directory(parent)?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    /// Copy a verified database to a new backup file.
    ///
    /// The source remains unchanged. For encrypted databases, the key is used
    /// to authenticate and verify the source before the backup is published.
    pub fn backup_encrypted(
        source_path: impl AsRef<Path>,
        backup_path: impl AsRef<Path>,
        key: &[u8],
    ) -> Result<()> {
        let key = EncryptionKey::from_bytes(key)?;
        let source_file = open_database_file(source_path.as_ref(), false)?;
        let source = Self::from_file(source_file, Some(key), false)?;
        drop(source);
        publish_file_copy(source_path.as_ref(), backup_path.as_ref())
    }

    /// Restore an encrypted backup to a new destination.
    pub fn restore_encrypted(
        backup_path: impl AsRef<Path>,
        destination_path: impl AsRef<Path>,
        key: &[u8],
    ) -> Result<()> {
        let key = EncryptionKey::from_bytes(key)?;
        let backup_file = open_database_file(backup_path.as_ref(), false)?;
        let backup = Self::from_file(backup_file, Some(key), false)?;
        drop(backup);
        publish_file_copy(backup_path.as_ref(), destination_path.as_ref())
    }

    /// Copy a verified plaintext database to a new backup file.
    pub fn backup(source_path: impl AsRef<Path>, backup_path: impl AsRef<Path>) -> Result<()> {
        let source_file = open_database_file(source_path.as_ref(), false)?;
        let source = Self::from_file(source_file, None, false)?;
        drop(source);
        publish_file_copy(source_path.as_ref(), backup_path.as_ref())
    }

    /// Restore a plaintext backup to a new destination.
    pub fn restore(
        backup_path: impl AsRef<Path>,
        destination_path: impl AsRef<Path>,
    ) -> Result<()> {
        let backup_file = open_database_file(backup_path.as_ref(), false)?;
        let backup = Self::from_file(backup_file, None, false)?;
        drop(backup);
        publish_file_copy(backup_path.as_ref(), destination_path.as_ref())
    }

    /// Copy an encrypted database to a new file under a new encryption key.
    pub fn rotate_encryption(
        source_path: impl AsRef<Path>,
        destination_path: impl AsRef<Path>,
        old_key: &[u8],
        new_key: &[u8],
    ) -> Result<()> {
        let old_key = EncryptionKey::from_bytes(old_key)?;
        let new_key = EncryptionKey::from_bytes(new_key)?;
        let source_file = open_database_file(source_path.as_ref(), false)?;
        let source = Self::from_file(source_file, Some(old_key), false)?;
        let documents = source.snapshot_for_rewrite()?;
        drop(source);

        let destination_path = destination_path.as_ref();
        if destination_path.exists() {
            return Err(Error::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
        }
        let temp_path = adjacent_temp_path(destination_path, "key-rotation")?;
        let result = (|| {
            let destination_file = open_database_file(&temp_path, true)?;
            let destination = Self::from_file(destination_file, Some(new_key), true)?;
            destination.transaction(|transaction| {
                for (key, value) in documents {
                    transaction.put_value(key, value)?;
                }
                Ok(())
            })?;
            drop(destination);
            publish_temp_file(&temp_path, destination_path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    /// Rebuild an openable database into an adjacent compacted file and publish it.
    ///
    /// The database must be closed by all application processes before compaction.
    pub fn compact_encrypted(path: impl AsRef<Path>, key: &[u8]) -> Result<()> {
        let key = EncryptionKey::from_bytes(key)?;
        let database_path = path.as_ref();
        let source_file = open_database_file(database_path, false)?;
        let source = Self::from_file(source_file, Some(key.clone()), false)?;
        let documents = source.snapshot_for_rewrite()?;
        drop(source);

        let temp_path = adjacent_temp_path(database_path, "compaction")?;
        let result = (|| {
            let compacted_file = open_database_file(&temp_path, true)?;
            let compacted = Self::from_file(compacted_file, Some(key), true)?;
            compacted.transaction(|transaction| {
                for (key, value) in documents {
                    transaction.put_value(key, value)?;
                }
                Ok(())
            })?;
            drop(compacted);
            replace_published_file(&temp_path, database_path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    /// Rebuild a closed plaintext database into fixed-size copy-on-write pages.
    pub fn compact(path: impl AsRef<Path>) -> Result<()> {
        let database_path = path.as_ref();
        let source_file = open_database_file(database_path, false)?;
        let source = Self::from_file(source_file, None, false)?;
        let documents = source.snapshot_for_rewrite()?;
        drop(source);

        let temp_path = adjacent_temp_path(database_path, "compaction")?;
        let result = (|| {
            let compacted_file = open_database_file(&temp_path, true)?;
            let mut compacted_file = compacted_file;
            page_tree::initialize(&mut compacted_file, &documents)?;
            drop(compacted_file);
            replace_published_file(&temp_path, database_path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    fn from_file(
        mut file: File,
        key: Option<EncryptionKey>,
        repair_incomplete_tail: bool,
    ) -> Result<Self> {
        FileExt::try_lock_exclusive(&file).map_err(|error| {
            if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                Error::DatabaseLocked
            } else {
                Error::Io(error)
            }
        })?;
        let mut recovery = storage::recover(&mut file, key, repair_incomplete_tail)?;
        let (index_fields, index_metadata) = recover_index_metadata(&mut recovery.documents);
        let mut inner = Inner {
            file,
            documents: recovery.documents,
            next_transaction_id: recovery.next_transaction_id,
            encryption: recovery.encryption,
            page_tree_state: recovery.page_tree_state,
            index_fields,
            index_metadata,
            indexes: BTreeMap::new(),
            poisoned: false,
        };
        let fields = inner.index_fields.iter().cloned().collect::<Vec<_>>();
        for (collection, field) in fields {
            rebuild_index(&mut inner, &collection, &field)?;
        }

        Ok(Self {
            inner: Arc::new(Mutex::new(inner)),
        })
    }

    /// Return whether this database is using encrypted storage.
    pub fn is_encrypted(&self) -> Result<bool> {
        Ok(self.lock()?.encryption.is_some())
    }

    /// Create an in-memory secondary index for a collection field.
    pub fn create_index(&self, collection: &str, field: &str) -> Result<()> {
        if collection.is_empty() || field.is_empty() {
            return Err(Error::InvalidKey);
        }
        let metadata_key = index_metadata_key(collection, field);
        self.transaction(|transaction| transaction.put_value(metadata_key, Value::Bool(true)))?;
        let mut inner = self.lock()?;
        ensure_healthy(&inner)?;
        inner
            .index_fields
            .insert((collection.to_owned(), field.to_owned()));
        rebuild_index(&mut inner, collection, field)
    }

    /// Remove an in-memory secondary index.
    pub fn drop_index(&self, collection: &str, field: &str) -> Result<()> {
        let metadata_key = index_metadata_key(collection, field);
        self.transaction(|transaction| {
            transaction.delete(&metadata_key)?;
            Ok(())
        })?;
        let mut inner = self.lock()?;
        ensure_healthy(&inner)?;
        inner
            .index_fields
            .remove(&(collection.to_owned(), field.to_owned()));
        inner
            .indexes
            .retain(|(indexed_collection, indexed_field, _), _| {
                indexed_collection != collection || indexed_field != field
            });
        Ok(())
    }

    #[doc(hidden)]
    pub fn accepts_open_key(&self, key: Option<&[u8]>) -> bool {
        let Ok(inner) = self.inner.lock() else {
            return false;
        };
        match (&inner.encryption, key) {
            (None, None) => true,
            (Some(encryption), Some(candidate)) => encryption.key.matches(candidate),
            _ => false,
        }
    }

    /// Execute a group of document mutations atomically.
    ///
    /// Changes become visible only after a log commit or page-tree root has
    /// been published and `sync_data` succeeds.
    pub fn transaction<T>(
        &self,
        operation: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let mut inner = self.lock()?;
        ensure_healthy(&inner)?;
        let mut transaction = Transaction {
            base: &inner.documents,
            staged: BTreeMap::new(),
        };
        let result = operation(&mut transaction)?;

        if transaction.staged.is_empty() {
            return Ok(result);
        }
        let staged = std::mem::take(&mut transaction.staged);
        drop(transaction);

        let transaction_id = inner.next_transaction_id;
        if transaction_id == u64::MAX {
            return Err(Error::Corruption("transaction ID space exhausted".into()));
        }
        let commit_result = {
            let Inner {
                file,
                encryption,
                page_tree_state,
                documents,
                index_metadata,
                ..
            } = &mut *inner;
            if let Some(state) = page_tree_state {
                let mut next_documents = documents.clone();
                next_documents.extend(
                    index_metadata
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
                for (key, value) in &staged {
                    if let Some(value) = value {
                        next_documents.insert(key.clone(), value.clone());
                    } else {
                        next_documents.remove(key);
                    }
                }
                page_tree::commit(file, state, &next_documents)
            } else {
                storage::commit(file, transaction_id, &staged, encryption.as_mut())
            }
        };
        if let Err(error) = commit_result {
            inner.poisoned = true;
            return Err(error);
        }

        for (key, value) in staged {
            if key.starts_with(INDEX_METADATA_PREFIX) {
                if let Some(value) = value {
                    inner.index_metadata.insert(key, value);
                } else {
                    inner.index_metadata.remove(&key);
                }
                continue;
            }
            let old_value = inner.documents.get(&key).cloned();
            if let Some(new_value) = value.clone() {
                inner.documents.insert(key.clone(), new_value);
            } else {
                inner.documents.remove(&key);
            }
            update_indexes(&mut inner, &key, old_value.as_ref(), value.as_ref());
        }
        inner.next_transaction_id += 1;
        Ok(result)
    }

    /// Store or replace a JSON-compatible document.
    pub fn put<T: Serialize>(&self, key: impl Into<String>, value: &T) -> Result<()> {
        let key = key.into();
        let value = serde_json::to_value(value)?;
        self.transaction(move |transaction| transaction.put_value(key, value))
    }

    /// Load and deserialize a document, or return `None` when it does not exist.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        validate_key(key)?;
        let inner = self.lock()?;
        ensure_healthy(&inner)?;
        inner
            .documents
            .get(key)
            .map(|value| serde_json::from_value(value.clone()).map_err(Error::from))
            .transpose()
    }

    /// Remove a document and return whether it existed.
    pub fn delete(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        self.transaction(|transaction| {
            let existed = transaction.contains_key(key);
            transaction.delete(key)?;
            Ok(existed)
        })
    }

    /// Return all documents in lexicographic key order.
    pub fn documents(&self) -> Result<Vec<(String, Value)>> {
        let inner = self.lock()?;
        ensure_healthy(&inner)?;
        Ok(inner
            .documents
            .iter()
            .filter(|(key, _)| !key.starts_with(INDEX_METADATA_PREFIX))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect())
    }

    fn snapshot_for_rewrite(&self) -> Result<BTreeMap<String, Value>> {
        let inner = self.lock()?;
        ensure_healthy(&inner)?;
        let mut documents = inner.documents.clone();
        documents.extend(
            inner
                .index_metadata
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        Ok(documents)
    }

    /// Access a document collection.
    pub fn collection(&self, name: impl Into<String>) -> Result<Collection> {
        let name = name.into();
        validate_key(&name)?;
        Ok(Collection {
            database: self.clone(),
            name,
        })
    }

    fn documents_with_prefix(&self, prefix: &str) -> Result<Vec<(String, Value)>> {
        let inner = self.lock()?;
        ensure_healthy(&inner)?;
        Ok(inner
            .documents
            .range(prefix.to_owned()..)
            .take_while(|(key, _)| key.starts_with(prefix))
            .map(|(key, value)| (key[prefix.len()..].to_owned(), value.clone()))
            .collect())
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| Error::LockPoisoned)
    }
}

fn open_database_file(path: &Path, create_new: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create_new {
        options.create_new(true);
    } else {
        options.create(true).truncate(false);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let file = options.open(path)?;
    if create_new {
        file.sync_all()?;
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            sync_directory(parent)?;
        }
    }
    Ok(file)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let directory = File::open(path)?;
        directory.sync_all()?;
    }
    #[cfg(windows)]
    {
        // Windows directory handles require platform-specific APIs for fsync.
        // The destination file itself is fully synced before publication.
        let _ = path;
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
    }
    Ok(())
}

fn adjacent_temp_path(destination: &Path, operation: &str) -> Result<std::path::PathBuf> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = destination.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination path has no file name",
        )
    })?;
    Ok(parent.join(format!(
        ".{}.swiftdb-{}-{}-{}",
        file_name.to_string_lossy(),
        operation,
        std::process::id(),
        MIGRATION_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    )))
}

fn publish_temp_file(temp_path: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::hard_link(temp_path, destination)?;
    fs::remove_file(temp_path)?;
    sync_directory(parent)?;
    Ok(())
}

fn publish_file_copy(source: &Path, destination: &Path) -> Result<()> {
    if destination.exists() {
        return Err(Error::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
    }
    let temp_path = adjacent_temp_path(destination, "backup")?;
    let result = (|| {
        fs::copy(source, &temp_path)?;
        let file = OpenOptions::new().read(true).write(true).open(&temp_path)?;
        file.sync_all()?;
        drop(file);
        publish_temp_file(&temp_path, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn replace_published_file(temp_path: &Path, destination: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        fs::rename(temp_path, destination)?;
    }
    #[cfg(windows)]
    {
        if destination.exists() {
            fs::remove_file(destination)?;
        }
        fs::rename(temp_path, destination)?;
    }
    #[cfg(not(any(unix, windows)))]
    {
        fs::rename(temp_path, destination)?;
    }
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    sync_directory(parent)
}

fn index_metadata_key(collection: &str, field: &str) -> String {
    format!("{INDEX_METADATA_PREFIX}{collection}\0{field}")
}

fn recover_index_metadata(
    documents: &mut BTreeMap<String, Value>,
) -> (BTreeSet<(String, String)>, BTreeMap<String, Value>) {
    let mut fields = BTreeSet::new();
    let mut metadata_entries = BTreeMap::new();
    let metadata_keys = documents
        .keys()
        .filter(|key| key.starts_with(INDEX_METADATA_PREFIX))
        .cloned()
        .collect::<Vec<_>>();
    for key in metadata_keys {
        if let Some(metadata) = key.strip_prefix(INDEX_METADATA_PREFIX) {
            if let Some((collection, field)) = metadata.split_once('\0') {
                if !collection.is_empty()
                    && !field.is_empty()
                    && documents
                        .get(&key)
                        .is_some_and(|value| value.as_bool() == Some(true))
                {
                    fields.insert((collection.to_owned(), field.to_owned()));
                    metadata_entries.insert(key.clone(), Value::Bool(true));
                }
            }
        }
        documents.remove(&key);
    }
    (fields, metadata_entries)
}

fn rebuild_index(inner: &mut Inner, collection: &str, field: &str) -> Result<()> {
    inner
        .indexes
        .retain(|(indexed_collection, indexed_field, _), _| {
            indexed_collection != collection || indexed_field != field
        });

    let collection_prefix = format!("{}{}:", collection.len(), collection);
    for (storage_key, document) in &inner.documents {
        let Some(rest) = storage_key.strip_prefix(&collection_prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let Some(indexed_value) = document.get(field) else {
            continue;
        };
        let canonical = serde_json::to_vec(indexed_value)?;
        inner
            .indexes
            .entry((
                collection.to_owned(),
                field.to_owned(),
                String::from_utf8_lossy(&canonical).into_owned(),
            ))
            .or_default()
            .insert(storage_key.clone());
    }
    Ok(())
}

fn storage_collection(storage_key: &str) -> Option<&str> {
    let colon = storage_key.find(':')?;
    let prefix = &storage_key[..colon];
    let digit_len = prefix
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let name_len = prefix[..digit_len].parse::<usize>().ok()?;
    let name = prefix.get(digit_len..)?;
    (name.len() == name_len).then_some(name)
}

fn update_indexes(
    inner: &mut Inner,
    storage_key: &str,
    old_document: Option<&Value>,
    new_document: Option<&Value>,
) {
    let Some(collection) = storage_collection(storage_key) else {
        return;
    };
    let active_fields = inner
        .index_fields
        .iter()
        .filter_map(|(indexed_collection, field)| {
            (indexed_collection == collection).then_some(field.clone())
        })
        .collect::<Vec<_>>();

    for field in active_fields {
        if let Some(old_document) = old_document
            && let Some(old_value) = old_document.get(&field)
            && let Ok(canonical) = serde_json::to_vec(old_value)
        {
            let key = (
                collection.to_owned(),
                field.clone(),
                String::from_utf8_lossy(&canonical).into_owned(),
            );
            if let Some(ids) = inner.indexes.get_mut(&key) {
                ids.remove(storage_key);
                if ids.is_empty() {
                    inner.indexes.remove(&key);
                }
            }
        }
        if let Some(new_document) = new_document
            && let Some(new_value) = new_document.get(&field)
            && let Ok(canonical) = serde_json::to_vec(new_value)
        {
            inner
                .indexes
                .entry((
                    collection.to_owned(),
                    field,
                    String::from_utf8_lossy(&canonical).into_owned(),
                ))
                .or_default()
                .insert(storage_key.to_owned());
        }
    }
}

/// A named group of JSON documents within a database.
#[derive(Clone)]
pub struct Collection {
    database: Database,
    name: String,
}

impl Collection {
    /// Return the collection's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn create_index(&self, field: &str) -> Result<()> {
        self.database.create_index(&self.name, field)
    }

    pub fn drop_index(&self, field: &str) -> Result<()> {
        self.database.drop_index(&self.name, field)
    }

    /// Insert a new document. Returns an error if its ID already exists.
    pub fn insert<T: Serialize>(&self, id: &str, document: &T) -> Result<()> {
        self.database
            .transaction(|transaction| self.insert_in(transaction, id, document))
    }

    /// Insert a document as part of an existing transaction.
    pub fn insert_in<T: Serialize>(
        &self,
        transaction: &mut Transaction<'_>,
        id: &str,
        document: &T,
    ) -> Result<()> {
        let key = self.storage_key(id)?;
        if transaction.contains_key(&key) {
            return Err(Error::AlreadyExists {
                collection: self.name.clone(),
                id: id.to_owned(),
            });
        }
        transaction.put(&key, document)
    }

    /// Replace or create a document with the specified ID.
    pub fn replace<T: Serialize>(&self, id: &str, document: &T) -> Result<()> {
        self.database
            .transaction(|transaction| self.replace_in(transaction, id, document))
    }

    /// Replace or create a document as part of an existing transaction.
    pub fn replace_in<T: Serialize>(
        &self,
        transaction: &mut Transaction<'_>,
        id: &str,
        document: &T,
    ) -> Result<()> {
        transaction.put(self.storage_key(id)?, document)
    }

    /// Mutate an existing document atomically. Returns `false` if the ID is absent.
    pub fn update<T>(&self, id: &str, update: impl FnOnce(&mut T) -> Result<()>) -> Result<bool>
    where
        T: DeserializeOwned + Serialize,
    {
        let key = self.storage_key(id)?;
        self.database.transaction(|transaction| {
            let Some(mut document) = transaction.get(&key)? else {
                return Ok(false);
            };
            update(&mut document)?;
            transaction.put(key, &document)?;
            Ok(true)
        })
    }

    /// Read a document by ID.
    pub fn get<T: DeserializeOwned>(&self, id: &str) -> Result<Option<T>> {
        self.database.get(&self.storage_key(id)?)
    }

    /// Read a document from an existing transaction's view.
    pub fn get_in<T: DeserializeOwned>(
        &self,
        transaction: &Transaction<'_>,
        id: &str,
    ) -> Result<Option<T>> {
        transaction.get(&self.storage_key(id)?)
    }

    /// Remove a document by ID and report whether it existed.
    pub fn delete(&self, id: &str) -> Result<bool> {
        self.database
            .transaction(|transaction| self.delete_in(transaction, id))
    }

    /// Delete a document as part of an existing transaction.
    pub fn delete_in(&self, transaction: &mut Transaction<'_>, id: &str) -> Result<bool> {
        let key = self.storage_key(id)?;
        let existed = transaction.contains_key(&key);
        transaction.delete(&key)?;
        Ok(existed)
    }

    /// Return every document in this collection in ID order.
    pub fn find_all<T: DeserializeOwned>(&self) -> Result<Vec<(String, T)>> {
        self.database
            .documents_with_prefix(&self.key_prefix())?
            .into_iter()
            .map(|(id, value)| {
                serde_json::from_value(value)
                    .map(|document| (id, document))
                    .map_err(Error::from)
            })
            .collect()
    }

    /// Find documents whose top-level JSON field exactly equals `value`.
    pub fn find_by(&self, field: &str, value: &Value) -> Result<Vec<(String, Value)>> {
        let inner = self.database.lock()?;
        ensure_healthy(&inner)?;
        if inner
            .index_fields
            .contains(&(self.name.clone(), field.to_owned()))
        {
            let canonical = serde_json::to_vec(value)?;
            let index_key = (
                self.name.clone(),
                field.to_owned(),
                String::from_utf8_lossy(&canonical).into_owned(),
            );
            let mut matches = Vec::new();
            if let Some(storage_keys) = inner.indexes.get(&index_key) {
                for storage_key in storage_keys {
                    let Some(document) = inner.documents.get(storage_key) else {
                        continue;
                    };
                    if let Some(id) = storage_key.strip_prefix(&self.key_prefix()) {
                        matches.push((id.to_owned(), document.clone()));
                    }
                }
            }
            matches.sort_by(|left, right| left.0.cmp(&right.0));
            return Ok(matches);
        }
        drop(inner);
        Ok(self
            .database
            .documents_with_prefix(&self.key_prefix())?
            .into_iter()
            .filter(|(_, document)| document.get(field) == Some(value))
            .collect())
    }

    fn storage_key(&self, id: &str) -> Result<String> {
        validate_key(id)?;
        let key = format!("{}{}:{id}", self.name.len(), self.name);
        validate_key(&key)?;
        Ok(key)
    }

    fn key_prefix(&self) -> String {
        format!("{}{}:", self.name.len(), self.name)
    }
}

pub struct Transaction<'a> {
    base: &'a BTreeMap<String, Value>,
    staged: BTreeMap<String, Option<Value>>,
}

impl Transaction<'_> {
    /// Read the transaction's latest view, including its staged mutations.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        validate_key(key)?;
        self.value(key)
            .map(|value| serde_json::from_value(value.clone()).map_err(Error::from))
            .transpose()
    }

    /// Check whether a key exists in the transaction's latest view.
    pub fn contains_key(&self, key: &str) -> bool {
        self.value(key).is_some()
    }

    /// Stage a document mutation.
    pub fn put<T: Serialize>(&mut self, key: impl Into<String>, value: &T) -> Result<()> {
        self.put_value(key.into(), serde_json::to_value(value)?)
    }

    /// Stage a JSON value mutation.
    pub fn put_value(&mut self, key: String, value: Value) -> Result<()> {
        validate_key(&key)?;
        self.staged.insert(key, Some(value));
        Ok(())
    }

    /// Stage deletion of a document.
    pub fn delete(&mut self, key: &str) -> Result<()> {
        validate_key(key)?;
        self.staged.insert(key.to_owned(), None);
        Ok(())
    }

    fn value(&self, key: &str) -> Option<&Value> {
        match self.staged.get(key) {
            Some(value) => value.as_ref(),
            None => self.base.get(key),
        }
    }
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 1_048_576 {
        return Err(Error::InvalidKey);
    }
    Ok(())
}

fn ensure_healthy(inner: &Inner) -> Result<()> {
    if inner.poisoned {
        Err(Error::Poisoned)
    } else {
        Ok(())
    }
}

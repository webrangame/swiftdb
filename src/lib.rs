//! A small embedded JSON document database.
//!
//! The on-disk formats are append-only transaction logs. Format v1 stores
//! plaintext records; format v2 optionally encrypts and authenticates records
//! with an application-supplied key. A database file is exclusively locked
//! while open. Indexes and online compaction are not implemented yet.

#![forbid(unsafe_code)]

mod encryption;
mod storage;

use encryption::{EncryptionContext, EncryptionKey};
use fs2::FileExt;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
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

#[derive(Clone)]
pub struct Database {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    file: File,
    documents: BTreeMap<String, Value>,
    next_transaction_id: u64,
    encryption: Option<EncryptionContext>,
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
    /// must not already exist. If the copy fails after destination creation,
    /// remove that incomplete destination before retrying.
    pub fn migrate_to_encrypted(
        source_path: impl AsRef<Path>,
        encrypted_path: impl AsRef<Path>,
        key: &[u8],
    ) -> Result<()> {
        let key = EncryptionKey::from_bytes(key)?;
        let source_file = File::open(source_path)?;
        let source = Self::from_file(source_file, None, false)?;
        let documents = source.documents()?;

        let destination_file = open_database_file(encrypted_path.as_ref(), true)?;
        let destination = Self::from_file(destination_file, Some(key), true)?;
        destination.transaction(|transaction| {
            for (document_key, value) in documents {
                transaction.put_value(document_key, value)?;
            }
            Ok(())
        })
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
        let recovery = storage::recover(&mut file, key, repair_incomplete_tail)?;

        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                file,
                documents: recovery.documents,
                next_transaction_id: recovery.next_transaction_id,
                encryption: recovery.encryption,
                poisoned: false,
            })),
        })
    }

    /// Return whether this database is using encrypted storage.
    pub fn is_encrypted(&self) -> Result<bool> {
        Ok(self.lock()?.encryption.is_some())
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
    /// The closure's changes become visible only after a complete commit record
    /// has been written and `sync_data` succeeds.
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
                file, encryption, ..
            } = &mut *inner;
            storage::commit(file, transaction_id, &staged, encryption.as_mut())
        };
        if let Err(error) = commit_result {
            inner.poisoned = true;
            return Err(error);
        }

        for (key, value) in staged {
            if let Some(value) = value {
                inner.documents.insert(key, value);
            } else {
                inner.documents.remove(&key);
            }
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
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect())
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

    Ok(options.open(path)?)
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

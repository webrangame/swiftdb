use crate::{
    Error, Result,
    encryption::{EncryptionContext, EncryptionKey, NONCE_SIZE, TAG_SIZE, random_nonce},
    page_tree,
};
use chacha20poly1305::{
    XNonce,
    aead::{Aead, Payload},
};
use crc32c::crc32c;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

const FILE_MAGIC: &[u8; 4] = b"SWDB";
const FRAME_MAGIC: &[u8; 4] = b"SWF1";
const ENCRYPTED_FRAME_V2_MAGIC: &[u8; 4] = b"SWE2";
const ENCRYPTED_FRAME_V3_MAGIC: &[u8; 4] = b"SWE3";
const FILE_HEADER_SIZE: usize = 12;
const ENCRYPTED_FILE_HEADER_PREFIX_SIZE: usize = 4 + 2 + 2 + NONCE_SIZE;
const ENCRYPTED_FILE_HEADER_SIZE: usize = ENCRYPTED_FILE_HEADER_PREFIX_SIZE + TAG_SIZE;
const FRAME_HEADER_SIZE: usize = 17;
const FRAME_TRAILER_SIZE: usize = 4;
const ENCRYPTED_FRAME_V2_HEADER_SIZE: usize = 4 + 4 + NONCE_SIZE;
const ENCRYPTED_FRAME_V3_HEADER_SIZE: usize = 4 + 4 + 8 + NONCE_SIZE;
const ENCRYPTED_FRAME_MAX_SIZE: usize = MAX_FRAME_SIZE + 9 + TAG_SIZE;
const MAX_KEY_SIZE: usize = 1_048_576;
const PLAINTEXT_FORMAT_VERSION: u16 = 1;
const LEGACY_ENCRYPTED_FORMAT_VERSION: u16 = 2;
const ENCRYPTED_FORMAT_VERSION: u16 = 3;
const MAX_SUPPORTED_FORMAT_VERSION: u16 = 4;
pub const FORMAT_VERSION: u16 = ENCRYPTED_FORMAT_VERSION;
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
const BEGIN: u8 = 1;
const PUT: u8 = 2;
const DELETE: u8 = 3;
const COMMIT: u8 = 4;

pub(super) struct Recovery {
    pub(super) documents: BTreeMap<String, Value>,
    pub(super) next_transaction_id: u64,
    pub(super) encryption: Option<EncryptionContext>,
    pub(super) page_tree_state: Option<page_tree::State>,
}

struct DecodedFrame {
    kind: u8,
    transaction_id: u64,
    payload: Vec<u8>,
    frame_len: usize,
    sequence: Option<u64>,
}

type PendingTransaction = (u64, u64, Option<u64>, BTreeMap<String, Option<Value>>);

pub(super) fn recover(
    file: &mut File,
    key: Option<EncryptionKey>,
    repair_incomplete_tail: bool,
) -> Result<Recovery> {
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        if !repair_incomplete_tail {
            return Err(Error::Corruption("empty source database".into()));
        }
        let encryption = match key {
            Some(key) => Some(write_encrypted_file_header(file, key)?),
            None => {
                write_plain_file_header(file)?;
                None
            }
        };
        file.sync_all()?;
        return Ok(Recovery {
            documents: BTreeMap::new(),
            next_transaction_id: 1,
            encryption,
            page_tree_state: None,
        });
    }

    if file_len < 8 {
        return Err(Error::Corruption("truncated file header".into()));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut prefix = [0u8; 8];
    file.read_exact(&mut prefix)?;
    if &prefix[..4] != FILE_MAGIC {
        return Err(Error::Corruption("invalid file magic".into()));
    }
    let version = u16::from_le_bytes([prefix[4], prefix[5]]);

    if version == 4 {
        if key.is_some() {
            return Err(Error::EncryptionModeMismatch);
        }
        let (documents, state) = page_tree::recover(file)?;
        file.seek(SeekFrom::End(0))?;
        return Ok(Recovery {
            documents,
            next_transaction_id: 1,
            encryption: None,
            page_tree_state: Some(state),
        });
    }

    let (mut offset, mut encryption) = match version {
        PLAINTEXT_FORMAT_VERSION => {
            if file_len < FILE_HEADER_SIZE as u64 {
                return Err(Error::Corruption("truncated file header".into()));
            }
            let mut header = [0u8; FILE_HEADER_SIZE];
            header[..8].copy_from_slice(&prefix);
            file.read_exact(&mut header[8..])?;
            if header[6..8] != [0, 0] {
                return Err(Error::Corruption(
                    "invalid reserved file-header bytes".into(),
                ));
            }
            let expected_crc = u32::from_le_bytes(header[8..12].try_into().unwrap());
            if crc32c(&header[..8]) != expected_crc {
                return Err(Error::Corruption("file header checksum mismatch".into()));
            }
            if key.is_some() {
                return Err(Error::EncryptionModeMismatch);
            }
            (FILE_HEADER_SIZE as u64, None)
        }
        LEGACY_ENCRYPTED_FORMAT_VERSION | ENCRYPTED_FORMAT_VERSION => {
            let key = key.ok_or(Error::EncryptionKeyRequired)?;
            if file_len < ENCRYPTED_FILE_HEADER_SIZE as u64 {
                return Err(Error::Corruption("truncated encrypted file header".into()));
            }
            let mut header = [0u8; ENCRYPTED_FILE_HEADER_SIZE];
            header[..8].copy_from_slice(&prefix);
            file.read_exact(&mut header[8..])?;
            if header[6..8] != [0, 0] {
                return Err(Error::Corruption(
                    "invalid reserved file-header bytes".into(),
                ));
            }
            let file_id: [u8; NONCE_SIZE] = header[8..8 + NONCE_SIZE].try_into().unwrap();
            verify_encrypted_file_header(&key, &file_id, &header)?;
            (
                ENCRYPTED_FILE_HEADER_SIZE as u64,
                Some(EncryptionContext {
                    key,
                    file_id,
                    format_version: version,
                    next_frame_sequence: (version == ENCRYPTED_FORMAT_VERSION).then_some(0),
                }),
            )
        }
        found => {
            return Err(Error::UnsupportedVersion {
                found,
                supported: MAX_SUPPORTED_FORMAT_VERSION,
            });
        }
    };

    let mut documents = BTreeMap::new();
    let mut pending: Option<PendingTransaction> = None;
    let mut highest_transaction_id = 0u64;
    while offset < file_len {
        let frame_start = offset;
        let remaining = file_len - offset;
        let sequence_before = encryption
            .as_ref()
            .and_then(|context| context.next_frame_sequence);
        let frame = read_frame(file, offset, remaining, encryption.as_ref())?;
        let Some(frame) = frame else {
            offset = pending
                .as_ref()
                .map_or(frame_start, |(_, start, _, _)| *start);
            break;
        };
        if let Some(sequence) = frame.sequence {
            let context = encryption
                .as_mut()
                .ok_or_else(|| Error::Corruption("unexpected encrypted frame sequence".into()))?;
            if context.next_frame_sequence != Some(sequence) {
                return Err(Error::Corruption(
                    "encrypted frame sequence is not contiguous".into(),
                ));
            }
            context.next_frame_sequence =
                Some(sequence.checked_add(1).ok_or_else(|| {
                    Error::Corruption("encrypted frame sequence exhausted".into())
                })?);
        }
        offset += frame.frame_len as u64;

        match frame.kind {
            BEGIN => {
                if !frame.payload.is_empty() || pending.is_some() {
                    return Err(Error::Corruption(
                        "nested or malformed transaction begin".into(),
                    ));
                }
                if frame.transaction_id <= highest_transaction_id {
                    return Err(Error::Corruption(
                        "transaction IDs are not increasing".into(),
                    ));
                }
                highest_transaction_id = frame.transaction_id;
                pending = Some((
                    frame.transaction_id,
                    frame_start,
                    sequence_before,
                    BTreeMap::new(),
                ));
            }
            PUT => {
                let (pending_id, _, _, changes) = pending
                    .as_mut()
                    .ok_or_else(|| Error::Corruption("put outside transaction".into()))?;
                if *pending_id != frame.transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                let (key, value) = decode_put(&frame.payload)?;
                changes.insert(key, Some(value));
            }
            DELETE => {
                let (pending_id, _, _, changes) = pending
                    .as_mut()
                    .ok_or_else(|| Error::Corruption("delete outside transaction".into()))?;
                if *pending_id != frame.transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                let key = decode_key(&frame.payload)?;
                changes.insert(key, None);
            }
            COMMIT => {
                if !frame.payload.is_empty() {
                    return Err(Error::Corruption("malformed transaction commit".into()));
                }
                let (pending_id, _, _, changes) = pending
                    .take()
                    .ok_or_else(|| Error::Corruption("commit outside transaction".into()))?;
                if pending_id != frame.transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                apply_changes(&mut documents, changes);
            }
            kind => return Err(Error::Corruption(format!("unknown record type {kind}"))),
        }
    }

    if let Some((_, start, start_sequence, _)) = pending {
        offset = start;
        if let Some(context) = encryption.as_mut() {
            context.next_frame_sequence = start_sequence;
        }
    }
    if offset < file_len && repair_incomplete_tail {
        file.set_len(offset)?;
        file.sync_all()?;
    }
    file.seek(SeekFrom::End(0))?;
    Ok(Recovery {
        documents,
        next_transaction_id: highest_transaction_id.saturating_add(1).max(1),
        encryption,
        page_tree_state: None,
    })
}

pub(super) fn commit(
    file: &mut File,
    transaction_id: u64,
    changes: &BTreeMap<String, Option<Value>>,
    encryption: Option<&mut EncryptionContext>,
) -> Result<()> {
    let mut next_frame_sequence = encryption
        .as_ref()
        .and_then(|context| context.next_frame_sequence);
    let mut frames = Vec::with_capacity(changes.len() + 2);
    frames.push(encode_frame(
        BEGIN,
        transaction_id,
        &[],
        encryption.as_deref(),
        &mut next_frame_sequence,
    )?);
    for (key, value) in changes {
        if let Some(value) = value {
            let mut payload = Vec::new();
            let key_bytes = key.as_bytes();
            let key_len = u32::try_from(key_bytes.len())
                .map_err(|_| Error::InvalidKey)?
                .to_le_bytes();
            payload.extend_from_slice(&key_len);
            payload.extend_from_slice(key_bytes);
            serde_json::to_writer(&mut payload, value)?;
            frames.push(encode_frame(
                PUT,
                transaction_id,
                &payload,
                encryption.as_deref(),
                &mut next_frame_sequence,
            )?);
        } else {
            frames.push(encode_frame(
                DELETE,
                transaction_id,
                key.as_bytes(),
                encryption.as_deref(),
                &mut next_frame_sequence,
            )?);
        }
    }
    frames.push(encode_frame(
        COMMIT,
        transaction_id,
        &[],
        encryption.as_deref(),
        &mut next_frame_sequence,
    )?);
    if let Some(context) = encryption {
        context.next_frame_sequence = next_frame_sequence;
    }

    file.seek(SeekFrom::End(0))?;
    for frame in frames {
        file.write_all(&frame)?;
    }
    file.sync_data()?;
    Ok(())
}

fn read_frame(
    file: &mut File,
    offset: u64,
    remaining: u64,
    encryption: Option<&EncryptionContext>,
) -> Result<Option<DecodedFrame>> {
    match encryption {
        Some(encryption) => read_encrypted_frame(file, offset, remaining, encryption),
        None => read_plain_frame(file, offset, remaining),
    }
}

fn read_plain_frame(file: &mut File, offset: u64, remaining: u64) -> Result<Option<DecodedFrame>> {
    if remaining < FRAME_HEADER_SIZE as u64 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0u8; FRAME_HEADER_SIZE];
    file.read_exact(&mut header)?;
    if &header[..4] != FRAME_MAGIC {
        return Err(Error::Corruption(format!(
            "invalid frame magic at byte {offset}"
        )));
    }
    let kind = header[4];
    let transaction_id = u64::from_le_bytes(header[5..13].try_into().unwrap());
    let payload_len = u32::from_le_bytes(header[13..17].try_into().unwrap()) as usize;
    if payload_len > MAX_FRAME_SIZE {
        return Err(Error::Corruption(format!(
            "frame exceeds maximum size at byte {offset}"
        )));
    }
    let frame_len = FRAME_HEADER_SIZE + payload_len + FRAME_TRAILER_SIZE;
    if remaining < frame_len as u64 {
        return Ok(None);
    }

    let mut payload = vec![0u8; payload_len];
    file.read_exact(&mut payload)?;
    let mut checksum = [0u8; FRAME_TRAILER_SIZE];
    file.read_exact(&mut checksum)?;
    let mut checked = Vec::with_capacity(FRAME_HEADER_SIZE + payload_len);
    checked.extend_from_slice(&header);
    checked.extend_from_slice(&payload);
    if crc32c(&checked) != u32::from_le_bytes(checksum) {
        return Err(Error::Corruption(format!(
            "frame checksum mismatch at byte {offset}"
        )));
    }
    Ok(Some(DecodedFrame {
        kind,
        transaction_id,
        payload,
        frame_len,
        sequence: None,
    }))
}

fn read_encrypted_frame(
    file: &mut File,
    offset: u64,
    remaining: u64,
    encryption: &EncryptionContext,
) -> Result<Option<DecodedFrame>> {
    let (header_size, expected_magic, sequence_offset, nonce_offset) =
        match encryption.format_version {
            LEGACY_ENCRYPTED_FORMAT_VERSION => (
                ENCRYPTED_FRAME_V2_HEADER_SIZE,
                ENCRYPTED_FRAME_V2_MAGIC,
                None,
                8,
            ),
            ENCRYPTED_FORMAT_VERSION => (
                ENCRYPTED_FRAME_V3_HEADER_SIZE,
                ENCRYPTED_FRAME_V3_MAGIC,
                Some(8),
                16,
            ),
            version => {
                return Err(Error::UnsupportedVersion {
                    found: version,
                    supported: FORMAT_VERSION,
                });
            }
        };
    if remaining < header_size as u64 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut header = vec![0u8; header_size];
    file.read_exact(&mut header)?;
    if &header[..4] != expected_magic {
        return Err(Error::Corruption(format!(
            "invalid encrypted frame magic at byte {offset}"
        )));
    }
    let ciphertext_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(9 + TAG_SIZE..=ENCRYPTED_FRAME_MAX_SIZE).contains(&ciphertext_len) {
        return Err(Error::Corruption(format!(
            "encrypted frame exceeds maximum size at byte {offset}"
        )));
    }
    let frame_len = header_size + ciphertext_len;
    if remaining < frame_len as u64 {
        return Ok(None);
    }

    let mut ciphertext = vec![0u8; ciphertext_len];
    file.read_exact(&mut ciphertext)?;
    let mut aad = Vec::with_capacity(NONCE_SIZE + header.len());
    aad.extend_from_slice(&encryption.file_id);
    aad.extend_from_slice(&header);
    let cipher = encryption.key.cipher()?;
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&header[nonce_offset..]),
            Payload {
                msg: &ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| Error::AuthenticationFailed)?;
    if plaintext.len() < 9 {
        return Err(Error::Corruption(format!(
            "encrypted frame payload is too short at byte {offset}"
        )));
    }
    let payload_len = plaintext.len() - 9;
    if payload_len > MAX_FRAME_SIZE {
        return Err(Error::Corruption(format!(
            "encrypted frame exceeds maximum size at byte {offset}"
        )));
    }
    Ok(Some(DecodedFrame {
        kind: plaintext[0],
        transaction_id: u64::from_le_bytes(plaintext[1..9].try_into().unwrap()),
        payload: plaintext[9..].to_vec(),
        frame_len,
        sequence: sequence_offset
            .map(|offset| u64::from_le_bytes(header[offset..offset + 8].try_into().unwrap())),
    }))
}

fn write_plain_file_header(file: &mut File) -> Result<()> {
    let mut header = Vec::with_capacity(FILE_HEADER_SIZE);
    header.extend_from_slice(FILE_MAGIC);
    header.extend_from_slice(&PLAINTEXT_FORMAT_VERSION.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    let checksum = crc32c(&header);
    header.extend_from_slice(&checksum.to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header)?;
    Ok(())
}

fn write_encrypted_file_header(file: &mut File, key: EncryptionKey) -> Result<EncryptionContext> {
    let file_id = random_nonce()?;
    let mut header = Vec::with_capacity(ENCRYPTED_FILE_HEADER_SIZE);
    header.extend_from_slice(FILE_MAGIC);
    header.extend_from_slice(&ENCRYPTED_FORMAT_VERSION.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&file_id);

    let cipher = key.cipher()?;
    let tag = cipher
        .encrypt(
            XNonce::from_slice(&file_id),
            Payload {
                msg: &[],
                aad: &header,
            },
        )
        .map_err(|_| Error::EncryptionFailed)?;
    if tag.len() != TAG_SIZE {
        return Err(Error::EncryptionFailed);
    }
    header.extend_from_slice(&tag);
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header)?;
    Ok(EncryptionContext {
        key,
        file_id,
        format_version: ENCRYPTED_FORMAT_VERSION,
        next_frame_sequence: Some(0),
    })
}

fn verify_encrypted_file_header(
    key: &EncryptionKey,
    file_id: &[u8; NONCE_SIZE],
    header: &[u8; ENCRYPTED_FILE_HEADER_SIZE],
) -> Result<()> {
    let cipher = key.cipher()?;
    cipher
        .decrypt(
            XNonce::from_slice(file_id),
            Payload {
                msg: &header[ENCRYPTED_FILE_HEADER_PREFIX_SIZE..],
                aad: &header[..ENCRYPTED_FILE_HEADER_PREFIX_SIZE],
            },
        )
        .map_err(|_| Error::AuthenticationFailed)?;
    Ok(())
}

fn encode_frame(
    kind: u8,
    transaction_id: u64,
    payload: &[u8],
    encryption: Option<&EncryptionContext>,
    next_frame_sequence: &mut Option<u64>,
) -> Result<Vec<u8>> {
    if payload.len() > MAX_FRAME_SIZE {
        return Err(Error::RecordTooLarge);
    }
    match encryption {
        Some(encryption) => encode_encrypted_frame(
            kind,
            transaction_id,
            payload,
            encryption,
            next_frame_sequence,
        ),
        None => encode_plain_frame(kind, transaction_id, payload),
    }
}

fn encode_plain_frame(kind: u8, transaction_id: u64, payload: &[u8]) -> Result<Vec<u8>> {
    let mut frame = Vec::with_capacity(FRAME_HEADER_SIZE + payload.len() + FRAME_TRAILER_SIZE);
    frame.extend_from_slice(FRAME_MAGIC);
    frame.push(kind);
    frame.extend_from_slice(&transaction_id.to_le_bytes());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    let checksum = crc32c(&frame);
    frame.extend_from_slice(&checksum.to_le_bytes());
    Ok(frame)
}

fn encode_encrypted_frame(
    kind: u8,
    transaction_id: u64,
    payload: &[u8],
    encryption: &EncryptionContext,
    next_frame_sequence: &mut Option<u64>,
) -> Result<Vec<u8>> {
    let mut plaintext = Vec::with_capacity(9 + payload.len());
    plaintext.push(kind);
    plaintext.extend_from_slice(&transaction_id.to_le_bytes());
    plaintext.extend_from_slice(payload);

    let nonce = random_nonce()?;
    let ciphertext_len = plaintext
        .len()
        .checked_add(TAG_SIZE)
        .ok_or(Error::RecordTooLarge)?;
    let ciphertext_len = u32::try_from(ciphertext_len).map_err(|_| Error::RecordTooLarge)?;
    let sequence =
        if encryption.format_version == ENCRYPTED_FORMAT_VERSION {
            Some(next_frame_sequence.ok_or_else(|| {
                Error::Corruption("encrypted frame sequence is unavailable".into())
            })?)
        } else {
            None
        };
    let (header_size, magic) = match encryption.format_version {
        LEGACY_ENCRYPTED_FORMAT_VERSION => {
            (ENCRYPTED_FRAME_V2_HEADER_SIZE, ENCRYPTED_FRAME_V2_MAGIC)
        }
        ENCRYPTED_FORMAT_VERSION => (ENCRYPTED_FRAME_V3_HEADER_SIZE, ENCRYPTED_FRAME_V3_MAGIC),
        version => {
            return Err(Error::UnsupportedVersion {
                found: version,
                supported: FORMAT_VERSION,
            });
        }
    };
    let mut header = Vec::with_capacity(header_size);
    header.extend_from_slice(magic);
    header.extend_from_slice(&ciphertext_len.to_le_bytes());
    if let Some(sequence) = sequence {
        header.extend_from_slice(&sequence.to_le_bytes());
    }
    header.extend_from_slice(&nonce);
    let mut aad = Vec::with_capacity(NONCE_SIZE + header.len());
    aad.extend_from_slice(&encryption.file_id);
    aad.extend_from_slice(&header);

    let cipher = encryption.key.cipher()?;
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| Error::EncryptionFailed)?;
    if let Some(sequence) = sequence {
        *next_frame_sequence = Some(
            sequence
                .checked_add(1)
                .ok_or_else(|| Error::Corruption("encrypted frame sequence exhausted".into()))?,
        );
    }
    if ciphertext.len() > ENCRYPTED_FRAME_MAX_SIZE {
        return Err(Error::RecordTooLarge);
    }

    let mut frame = Vec::with_capacity(header.len() + ciphertext.len());
    frame.extend_from_slice(&header);
    frame.extend_from_slice(&ciphertext);
    Ok(frame)
}

fn decode_put(payload: &[u8]) -> Result<(String, Value)> {
    if payload.len() < 4 {
        return Err(Error::Corruption("truncated put record".into()));
    }
    let key_len = u32::from_le_bytes(payload[..4].try_into().unwrap()) as usize;
    if key_len == 0 || key_len > MAX_KEY_SIZE || payload.len() < 4 + key_len {
        return Err(Error::Corruption("invalid put key length".into()));
    }
    let key = decode_key(&payload[4..4 + key_len])?;
    let value = serde_json::from_slice(&payload[4 + key_len..])
        .map_err(|error| Error::Corruption(format!("invalid document JSON: {error}")))?;
    Ok((key, value))
}

fn decode_key(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() || bytes.len() > MAX_KEY_SIZE {
        return Err(Error::Corruption("invalid key length".into()));
    }
    String::from_utf8(bytes.to_vec())
        .map_err(|error| Error::Corruption(format!("invalid UTF-8 key: {error}")))
}

fn apply_changes(
    documents: &mut BTreeMap<String, Value>,
    changes: BTreeMap<String, Option<Value>>,
) {
    for (key, value) in changes {
        if let Some(value) = value {
            documents.insert(key, value);
        } else {
            documents.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use std::{fs::OpenOptions, io::Write};
    use tempfile::tempdir;

    #[test]
    fn legacy_encrypted_v2_files_remain_readable_and_writable() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("legacy-v2.swdb");
        let key_bytes = [0x42; crate::ENCRYPTION_KEY_SIZE];
        let key = EncryptionKey::from_bytes(&key_bytes).unwrap();
        let file_id = [0x19; NONCE_SIZE];

        {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let mut header = Vec::new();
            header.extend_from_slice(FILE_MAGIC);
            header.extend_from_slice(&LEGACY_ENCRYPTED_FORMAT_VERSION.to_le_bytes());
            header.extend_from_slice(&0u16.to_le_bytes());
            header.extend_from_slice(&file_id);
            let tag = key
                .cipher()
                .unwrap()
                .encrypt(
                    XNonce::from_slice(&file_id),
                    Payload {
                        msg: &[],
                        aad: &header,
                    },
                )
                .unwrap();
            header.extend_from_slice(&tag);
            file.write_all(&header).unwrap();

            let mut encryption = EncryptionContext {
                key,
                file_id,
                format_version: LEGACY_ENCRYPTED_FORMAT_VERSION,
                next_frame_sequence: None,
            };
            let mut changes = BTreeMap::new();
            changes.insert("before-upgrade".to_owned(), Some(Value::from("readable")));
            commit(&mut file, 1, &changes, Some(&mut encryption)).unwrap();
        }

        let database = Database::open_encrypted(&path, &key_bytes).unwrap();
        assert_eq!(
            database.get::<String>("before-upgrade").unwrap(),
            Some("readable".to_owned())
        );
        database.put("legacy-write", &"supported").unwrap();
        drop(database);

        assert_eq!(
            u16::from_le_bytes(std::fs::read(&path).unwrap()[4..6].try_into().unwrap()),
            LEGACY_ENCRYPTED_FORMAT_VERSION
        );
        let reopened = Database::open_encrypted(path, &key_bytes).unwrap();
        assert_eq!(
            reopened.get::<String>("legacy-write").unwrap(),
            Some("supported".to_owned())
        );
    }
}

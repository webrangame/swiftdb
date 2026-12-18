use crate::{Error, Result};
use crc32c::crc32c;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

const FILE_MAGIC: &[u8; 4] = b"SWDB";
const FRAME_MAGIC: &[u8; 4] = b"SWF1";
const FILE_HEADER_SIZE: u64 = 12;
const FRAME_HEADER_SIZE: usize = 17;
const FRAME_TRAILER_SIZE: usize = 4;
const MAX_KEY_SIZE: usize = 1_048_576;
pub const FORMAT_VERSION: u16 = 1;
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
const BEGIN: u8 = 1;
const PUT: u8 = 2;
const DELETE: u8 = 3;
const COMMIT: u8 = 4;

pub(super) fn recover(file: &mut File) -> Result<(BTreeMap<String, Value>, u64)> {
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        write_file_header(file)?;
        file.sync_all()?;
        return Ok((BTreeMap::new(), 1));
    }
    if file_len < FILE_HEADER_SIZE {
        return Err(Error::Corruption("truncated file header".into()));
    }

    file.seek(SeekFrom::Start(0))?;
    let mut file_header = [0u8; FILE_HEADER_SIZE as usize];
    file.read_exact(&mut file_header)?;
    if &file_header[..4] != FILE_MAGIC {
        return Err(Error::Corruption("invalid file magic".into()));
    }
    let version = u16::from_le_bytes([file_header[4], file_header[5]]);
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion {
            found: version,
            supported: FORMAT_VERSION,
        });
    }
    let expected_crc = u32::from_le_bytes(file_header[8..12].try_into().unwrap());
    if crc32c(&file_header[..8]) != expected_crc {
        return Err(Error::Corruption("file header checksum mismatch".into()));
    }

    let mut documents = BTreeMap::new();
    let mut pending: Option<(u64, u64, BTreeMap<String, Option<Value>>)> = None;
    let mut offset = FILE_HEADER_SIZE;
    let mut highest_transaction_id = 0u64;
    while offset < file_len {
        let frame_start = offset;
        let remaining = file_len - offset;
        if remaining < FRAME_HEADER_SIZE as u64 {
            offset = pending.as_ref().map_or(frame_start, |(_, start, _)| *start);
            break;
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
            offset = pending.as_ref().map_or(frame_start, |(_, start, _)| *start);
            break;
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
        offset += frame_len as u64;

        match kind {
            BEGIN => {
                if payload_len != 0 || pending.is_some() {
                    return Err(Error::Corruption(
                        "nested or malformed transaction begin".into(),
                    ));
                }
                if transaction_id <= highest_transaction_id {
                    return Err(Error::Corruption(
                        "transaction IDs are not increasing".into(),
                    ));
                }
                highest_transaction_id = transaction_id;
                pending = Some((transaction_id, frame_start, BTreeMap::new()));
            }
            PUT => {
                let (pending_id, _, changes) = pending
                    .as_mut()
                    .ok_or_else(|| Error::Corruption("put outside transaction".into()))?;
                if *pending_id != transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                let (key, value) = decode_put(&payload)?;
                changes.insert(key, Some(value));
            }
            DELETE => {
                let (pending_id, _, changes) = pending
                    .as_mut()
                    .ok_or_else(|| Error::Corruption("delete outside transaction".into()))?;
                if *pending_id != transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                let key = decode_key(&payload)?;
                changes.insert(key, None);
            }
            COMMIT => {
                if payload_len != 0 {
                    return Err(Error::Corruption("malformed transaction commit".into()));
                }
                let (pending_id, _, changes) = pending
                    .take()
                    .ok_or_else(|| Error::Corruption("commit outside transaction".into()))?;
                if pending_id != transaction_id {
                    return Err(Error::Corruption("transaction ID mismatch".into()));
                }
                apply_changes(&mut documents, changes);
            }
            _ => return Err(Error::Corruption(format!("unknown record type {kind}"))),
        }
    }

    if let Some((_, start, _)) = pending {
        offset = start;
    }
    if offset < file_len {
        file.set_len(offset)?;
        file.sync_all()?;
    }
    file.seek(SeekFrom::End(0))?;
    Ok((documents, highest_transaction_id.saturating_add(1).max(1)))
}

pub(super) fn commit(
    file: &mut File,
    transaction_id: u64,
    changes: &BTreeMap<String, Option<Value>>,
) -> Result<()> {
    let mut frames = Vec::with_capacity(changes.len() + 2);
    frames.push(encode_frame(BEGIN, transaction_id, &[])?);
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
            frames.push(encode_frame(PUT, transaction_id, &payload)?);
        } else {
            frames.push(encode_frame(DELETE, transaction_id, key.as_bytes())?);
        }
    }
    frames.push(encode_frame(COMMIT, transaction_id, &[])?);

    file.seek(SeekFrom::End(0))?;
    for frame in frames {
        file.write_all(&frame)?;
    }
    file.sync_data()?;
    Ok(())
}

fn write_file_header(file: &mut File) -> Result<()> {
    let mut header = Vec::with_capacity(FILE_HEADER_SIZE as usize);
    header.extend_from_slice(FILE_MAGIC);
    header.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    let checksum = crc32c(&header);
    header.extend_from_slice(&checksum.to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header)?;
    Ok(())
}

fn encode_frame(kind: u8, transaction_id: u64, payload: &[u8]) -> Result<Vec<u8>> {
    if payload.len() > MAX_FRAME_SIZE {
        return Err(Error::RecordTooLarge);
    }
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

use crate::{Error, Result};
use crc32c::crc32c;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

const PAGE_SIZE: usize = 4096;
const FILE_VERSION: u16 = 4;
const FILE_HEADER_SIZE: usize = PAGE_SIZE;
const PAGE_MAGIC: &[u8; 4] = b"SWPG";
const PAGE_HEADER_SIZE: usize = 16;
const OVERFLOW_HEADER_SIZE: usize = 24;
const LEAF: u8 = 1;
const INTERNAL: u8 = 2;
const OVERFLOW: u8 = 3;
const INLINE_KEY_LIMIT: usize = 1024;
const MAX_KEY_SIZE: usize = 1_048_576;
const MAX_VALUE_SIZE: usize = 16 * 1024 * 1024;
const ROOT_SLOT_SIZE: usize = 32;
const ROOT_SLOTS_OFFSET: usize = 16;

#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
    generation: u64,
    root_page: u64,
    page_count: u64,
    active_slot: usize,
}

struct NodeRef {
    page: u64,
    min_key: String,
}

struct EncodedKey {
    bytes: Vec<u8>,
    min_key: String,
}

pub(crate) fn initialize(file: &mut File, documents: &BTreeMap<String, Value>) -> Result<State> {
    file.set_len(0)?;
    let mut header = [0u8; PAGE_SIZE];
    header[..4].copy_from_slice(b"SWDB");
    header[4..6].copy_from_slice(&FILE_VERSION.to_le_bytes());
    header[8..12].copy_from_slice(&(PAGE_SIZE as u32).to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header)?;
    file.sync_data()?;

    let mut pages = Vec::new();
    let root_page = build_tree(documents, 1, &mut pages)?;
    write_pages(file, 1, &pages)?;
    file.sync_data()?;
    let state = State {
        generation: 1,
        root_page,
        page_count: 1 + pages.len() as u64,
        active_slot: 0,
    };
    publish_root(file, &state)?;
    Ok(state)
}

pub(crate) fn recover(file: &mut File) -> Result<(BTreeMap<String, Value>, State)> {
    let file_len = file.metadata()?.len();
    if file_len < FILE_HEADER_SIZE as u64 {
        return Err(Error::Corruption("truncated B+Tree file header".into()));
    }
    let mut header = [0u8; PAGE_SIZE];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut header)?;
    if &header[..4] != b"SWDB"
        || u16::from_le_bytes(header[4..6].try_into().unwrap()) != FILE_VERSION
        || header[6..8] != [0, 0]
        || u32::from_le_bytes(header[8..12].try_into().unwrap()) != PAGE_SIZE as u32
        || header[12..ROOT_SLOTS_OFFSET] != [0; ROOT_SLOTS_OFFSET - 12]
        || header[ROOT_SLOTS_OFFSET + 2 * ROOT_SLOT_SIZE..]
            .iter()
            .any(|byte| *byte != 0)
    {
        return Err(Error::Corruption("invalid B+Tree file header".into()));
    }

    let mut valid_slots = Vec::new();
    for slot in 0..2 {
        let start = ROOT_SLOTS_OFFSET + slot * ROOT_SLOT_SIZE;
        if let Some((generation, root_page, page_count)) =
            decode_root_slot(&header[start..start + ROOT_SLOT_SIZE])
        {
            if page_count >= 1
                && page_count
                    .checked_mul(PAGE_SIZE as u64)
                    .is_some_and(|len| len <= file_len)
                && (root_page == 0 || root_page < page_count)
            {
                valid_slots.push((generation, root_page, page_count, slot));
            }
        }
    }
    let (generation, root_page, page_count, active_slot) = valid_slots
        .into_iter()
        .max_by_key(|(generation, _, _, _)| *generation)
        .ok_or_else(|| Error::Corruption("no valid B+Tree root publication".into()))?;

    let state = State {
        generation,
        root_page,
        page_count,
        active_slot,
    };
    let mut documents = BTreeMap::new();
    if root_page != 0 {
        let mut visited = HashSet::new();
        read_node(file, root_page, page_count, &mut documents, &mut visited, 0)?;
    }
    Ok((documents, state))
}

pub(crate) fn commit(
    file: &mut File,
    state: &mut State,
    documents: &BTreeMap<String, Value>,
) -> Result<()> {
    let mut pages = Vec::new();
    let root_page = build_tree(documents, state.page_count, &mut pages)?;
    write_pages(file, state.page_count, &pages)?;
    file.sync_data()?;

    let generation = state
        .generation
        .checked_add(1)
        .ok_or_else(|| Error::Corruption("B+Tree root generation exhausted".into()))?;
    let next = State {
        generation,
        root_page,
        page_count: state.page_count + pages.len() as u64,
        active_slot: 1 - state.active_slot,
    };
    publish_root(file, &next)?;
    *state = next;
    Ok(())
}

fn build_tree(
    documents: &BTreeMap<String, Value>,
    first_page: u64,
    pages: &mut Vec<[u8; PAGE_SIZE]>,
) -> Result<u64> {
    if documents.is_empty() {
        return Ok(0);
    }
    let mut leaves = Vec::new();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut used = PAGE_HEADER_SIZE;
    for (key, value) in documents {
        if key.is_empty() || key.len() > MAX_KEY_SIZE {
            return Err(Error::InvalidKey);
        }
        let key = encode_key(key, first_page, pages)?;
        let value_bytes = serde_json::to_vec(value)?;
        if value_bytes.len() > MAX_VALUE_SIZE {
            return Err(Error::RecordTooLarge);
        }
        let value_page = write_blob(&value_bytes, first_page, pages)?;
        let mut entry = key.bytes;
        entry.extend_from_slice(&(value_bytes.len() as u64).to_le_bytes());
        entry.extend_from_slice(&value_page.to_le_bytes());
        if entry.len() + PAGE_HEADER_SIZE > PAGE_SIZE {
            return Err(Error::RecordTooLarge);
        }
        if used + entry.len() > PAGE_SIZE {
            let min_key = entries[0].0.clone();
            leaves.push((min_key, make_node(LEAF, entries.len(), &entries)?));
            entries.clear();
            used = PAGE_HEADER_SIZE;
        }
        used += entry.len();
        entries.push((key.min_key, entry));
    }
    if !entries.is_empty() {
        let min_key = entries[0].0.clone();
        leaves.push((min_key, make_node(LEAF, entries.len(), &entries)?));
    }

    let mut level = Vec::with_capacity(leaves.len());
    for (min_key, page) in leaves {
        let page_id = first_page + pages.len() as u64;
        pages.push(page);
        level.push(NodeRef {
            page: page_id,
            min_key,
        });
    }

    while level.len() > 1 {
        let mut next_level = Vec::new();
        let mut group: Vec<(NodeRef, Vec<u8>)> = Vec::new();
        let mut used = PAGE_HEADER_SIZE + 8;
        for child in level {
            let separator = if group.is_empty() {
                Vec::new()
            } else {
                encode_key(&child.min_key, first_page, pages)?.bytes
            };
            let size = separator.len() + 8;
            if !group.is_empty() && used + size > PAGE_SIZE {
                if group.len() == 1 {
                    return Err(Error::RecordTooLarge);
                }
                let min_key = group[0].0.min_key.clone();
                let page = make_internal(&group)?;
                let page_id = first_page + pages.len() as u64;
                pages.push(page);
                next_level.push(NodeRef {
                    page: page_id,
                    min_key,
                });
                group.clear();
                used = PAGE_HEADER_SIZE + 8;
            }
            if !group.is_empty() {
                used += size;
            }
            group.push((child, separator));
        }
        if !group.is_empty() {
            let min_key = group[0].0.min_key.clone();
            let page = make_internal(&group)?;
            let page_id = first_page + pages.len() as u64;
            pages.push(page);
            next_level.push(NodeRef {
                page: page_id,
                min_key,
            });
        }
        level = next_level;
    }
    Ok(level[0].page)
}

fn encode_key(key: &str, first_page: u64, pages: &mut Vec<[u8; PAGE_SIZE]>) -> Result<EncodedKey> {
    let mut bytes = Vec::new();
    let key_len = u32::try_from(key.len()).map_err(|_| Error::InvalidKey)?;
    bytes.extend_from_slice(&key_len.to_le_bytes());
    if key.len() <= INLINE_KEY_LIMIT {
        bytes.push(0);
        bytes.extend_from_slice(key.as_bytes());
    } else {
        bytes.push(1);
        let page = write_blob(key.as_bytes(), first_page, pages)?;
        bytes.extend_from_slice(&page.to_le_bytes());
    }
    Ok(EncodedKey {
        bytes,
        min_key: key.to_owned(),
    })
}

fn write_blob(data: &[u8], first_page: u64, pages: &mut Vec<[u8; PAGE_SIZE]>) -> Result<u64> {
    if data.is_empty() {
        return Err(Error::Corruption(
            "cannot store an empty B+Tree blob".into(),
        ));
    }
    let chunk_size = PAGE_SIZE - OVERFLOW_HEADER_SIZE;
    let chunks: Vec<&[u8]> = data.chunks(chunk_size).collect();
    let first = first_page + pages.len() as u64;
    for (index, chunk) in chunks.iter().enumerate() {
        let next = if index + 1 == chunks.len() {
            0
        } else {
            first + index as u64 + 1
        };
        let mut page = [0u8; PAGE_SIZE];
        page[..4].copy_from_slice(PAGE_MAGIC);
        page[4] = OVERFLOW;
        page[12..20].copy_from_slice(&next.to_le_bytes());
        page[20..24].copy_from_slice(&(chunk.len() as u32).to_le_bytes());
        page[OVERFLOW_HEADER_SIZE..OVERFLOW_HEADER_SIZE + chunk.len()].copy_from_slice(chunk);
        seal_page(&mut page);
        pages.push(page);
    }
    Ok(first)
}

fn make_node(kind: u8, count: usize, entries: &[(String, Vec<u8>)]) -> Result<[u8; PAGE_SIZE]> {
    let mut page = [0u8; PAGE_SIZE];
    page[..4].copy_from_slice(PAGE_MAGIC);
    page[4] = kind;
    page[12..14].copy_from_slice(
        &u16::try_from(count)
            .map_err(|_| Error::RecordTooLarge)?
            .to_le_bytes(),
    );
    let mut offset = PAGE_HEADER_SIZE;
    for (_, entry) in entries {
        if offset + entry.len() > PAGE_SIZE {
            return Err(Error::RecordTooLarge);
        }
        page[offset..offset + entry.len()].copy_from_slice(entry);
        offset += entry.len();
    }
    seal_page(&mut page);
    Ok(page)
}

fn make_internal(group: &[(NodeRef, Vec<u8>)]) -> Result<[u8; PAGE_SIZE]> {
    let mut page = [0u8; PAGE_SIZE];
    page[..4].copy_from_slice(PAGE_MAGIC);
    page[4] = INTERNAL;
    page[12..14].copy_from_slice(
        &u16::try_from(group.len())
            .map_err(|_| Error::RecordTooLarge)?
            .to_le_bytes(),
    );
    let mut offset = PAGE_HEADER_SIZE;
    page[offset..offset + 8].copy_from_slice(&group[0].0.page.to_le_bytes());
    offset += 8;
    for (child, separator) in group.iter().skip(1) {
        if offset + separator.len() + 8 > PAGE_SIZE {
            return Err(Error::RecordTooLarge);
        }
        page[offset..offset + separator.len()].copy_from_slice(separator);
        offset += separator.len();
        page[offset..offset + 8].copy_from_slice(&child.page.to_le_bytes());
        offset += 8;
    }
    seal_page(&mut page);
    Ok(page)
}

fn seal_page(page: &mut [u8; PAGE_SIZE]) {
    page[8..12].fill(0);
    let checksum = crc32c(page);
    page[8..12].copy_from_slice(&checksum.to_le_bytes());
}

fn write_pages(file: &mut File, first_page: u64, pages: &[[u8; PAGE_SIZE]]) -> Result<()> {
    file.seek(SeekFrom::Start(first_page * PAGE_SIZE as u64))?;
    for page in pages {
        file.write_all(page)?;
    }
    Ok(())
}

fn publish_root(file: &mut File, state: &State) -> Result<()> {
    let mut slot = [0u8; ROOT_SLOT_SIZE];
    slot[..8].copy_from_slice(&state.generation.to_le_bytes());
    slot[8..16].copy_from_slice(&state.root_page.to_le_bytes());
    slot[16..24].copy_from_slice(&state.page_count.to_le_bytes());
    let checksum = crc32c(&slot[..24]);
    slot[24..28].copy_from_slice(&checksum.to_le_bytes());
    let offset = ROOT_SLOTS_OFFSET + state.active_slot * ROOT_SLOT_SIZE;
    file.seek(SeekFrom::Start(offset as u64))?;
    file.write_all(&slot)?;
    file.sync_data()?;
    Ok(())
}

fn decode_root_slot(slot: &[u8]) -> Option<(u64, u64, u64)> {
    if slot.len() != ROOT_SLOT_SIZE
        || slot[28..] != [0; ROOT_SLOT_SIZE - 28]
        || crc32c(&slot[..24]) != u32::from_le_bytes(slot[24..28].try_into().ok()?)
    {
        return None;
    }
    let generation = u64::from_le_bytes(slot[..8].try_into().ok()?);
    if generation == 0 {
        return None;
    }
    Some((
        generation,
        u64::from_le_bytes(slot[8..16].try_into().ok()?),
        u64::from_le_bytes(slot[16..24].try_into().ok()?),
    ))
}

fn read_node(
    file: &mut File,
    page_id: u64,
    page_count: u64,
    documents: &mut BTreeMap<String, Value>,
    visited: &mut HashSet<u64>,
    depth: usize,
) -> Result<String> {
    if page_id == 0 || page_id >= page_count || depth > 64 || !visited.insert(page_id) {
        return Err(Error::Corruption(
            "invalid or cyclic B+Tree node pointer".into(),
        ));
    }
    let page = read_page(file, page_id, page_count)?;
    let count = u16::from_le_bytes(page[12..14].try_into().unwrap()) as usize;
    let mut offset = PAGE_HEADER_SIZE;
    match page[4] {
        LEAF => {
            if count == 0 || page[14..16] != [0, 0] {
                return Err(Error::Corruption("empty B+Tree leaf page".into()));
            }
            let mut first_key = None;
            let mut previous_key: Option<String> = None;
            for _ in 0..count {
                let key = decode_key_record(&page, &mut offset, file, page_count)?;
                if previous_key
                    .as_ref()
                    .is_some_and(|previous| previous >= &key)
                {
                    return Err(Error::Corruption("unsorted B+Tree leaf keys".into()));
                }
                let value_len = take_u64(&page, &mut offset)?;
                if value_len > MAX_VALUE_SIZE as u64 {
                    return Err(Error::Corruption(
                        "B+Tree value exceeds maximum size".into(),
                    ));
                }
                let value_page = take_u64(&page, &mut offset)?;
                let value_bytes = read_blob(file, value_page, page_count, value_len as usize)?;
                let value = serde_json::from_slice(&value_bytes)
                    .map_err(|error| Error::Corruption(format!("invalid B+Tree JSON: {error}")))?;
                first_key.get_or_insert_with(|| key.clone());
                previous_key = Some(key.clone());
                if documents.insert(key, value).is_some() {
                    return Err(Error::Corruption("duplicate B+Tree key".into()));
                }
            }
            ensure_zero_padding(&page, offset)?;
            Ok(first_key.unwrap())
        }
        INTERNAL => {
            if count < 2 || page[14..16] != [0, 0] {
                return Err(Error::Corruption("invalid B+Tree internal page".into()));
            }
            let first_child = take_u64(&page, &mut offset)?;
            let mut children = vec![(first_child, None)];
            let mut previous_separator: Option<String> = None;
            for _ in 1..count {
                let separator = decode_key_record(&page, &mut offset, file, page_count)?;
                if previous_separator
                    .as_ref()
                    .is_some_and(|previous| previous >= &separator)
                {
                    return Err(Error::Corruption(
                        "unsorted B+Tree internal separators".into(),
                    ));
                }
                let child = take_u64(&page, &mut offset)?;
                children.push((child, Some(separator.clone())));
                previous_separator = Some(separator);
            }
            ensure_zero_padding(&page, offset)?;
            let mut first_key = None;
            for (child, separator) in children {
                let preceding_key = documents.last_key_value().map(|(key, _)| key.clone());
                let child_min = read_node(file, child, page_count, documents, visited, depth + 1)?;
                if separator
                    .as_ref()
                    .is_some_and(|separator| separator != &child_min)
                {
                    return Err(Error::Corruption(
                        "B+Tree separator does not match child".into(),
                    ));
                }
                if preceding_key
                    .as_ref()
                    .is_some_and(|previous| previous >= &child_min)
                {
                    return Err(Error::Corruption(
                        "B+Tree child key ranges overlap or are unordered".into(),
                    ));
                }
                if first_key.is_none() {
                    first_key = Some(child_min);
                }
            }
            Ok(first_key.unwrap())
        }
        _ => Err(Error::Corruption("unexpected B+Tree node page type".into())),
    }
}

fn decode_key_record(
    page: &[u8; PAGE_SIZE],
    offset: &mut usize,
    file: &mut File,
    page_count: u64,
) -> Result<String> {
    let key_len = take_u32(page, offset)? as usize;
    if key_len == 0 || key_len > MAX_KEY_SIZE {
        return Err(Error::Corruption("invalid B+Tree key length".into()));
    }
    let mode = take_u8(page, offset)?;
    let bytes = match mode {
        0 => take_bytes(page, offset, key_len)?.to_vec(),
        1 => {
            let pointer = take_u64(page, offset)?;
            read_blob(file, pointer, page_count, key_len)?
        }
        _ => return Err(Error::Corruption("invalid B+Tree key encoding".into())),
    };
    String::from_utf8(bytes)
        .map_err(|error| Error::Corruption(format!("invalid B+Tree UTF-8 key: {error}")))
}

fn read_blob(
    file: &mut File,
    first_page: u64,
    page_count: u64,
    expected_len: usize,
) -> Result<Vec<u8>> {
    if first_page == 0 || first_page >= page_count {
        return Err(Error::Corruption("invalid B+Tree blob pointer".into()));
    }
    let mut result = Vec::with_capacity(expected_len);
    let mut current = first_page;
    let mut visited = HashSet::new();
    while current != 0 {
        if current >= page_count || !visited.insert(current) || result.len() > expected_len {
            return Err(Error::Corruption("cyclic or oversized B+Tree blob".into()));
        }
        let page = read_page(file, current, page_count)?;
        if page[4] != OVERFLOW {
            return Err(Error::Corruption("invalid B+Tree overflow page".into()));
        }
        if page[14..16] != [0, 0] {
            return Err(Error::Corruption("invalid B+Tree overflow header".into()));
        }
        let next = u64::from_le_bytes(page[12..20].try_into().unwrap());
        let len = u32::from_le_bytes(page[20..24].try_into().unwrap()) as usize;
        if len == 0 || len > PAGE_SIZE - OVERFLOW_HEADER_SIZE {
            return Err(Error::Corruption("invalid B+Tree overflow length".into()));
        }
        let end = OVERFLOW_HEADER_SIZE + len;
        result.extend_from_slice(&page[OVERFLOW_HEADER_SIZE..end]);
        ensure_zero_padding(&page, end)?;
        current = next;
    }
    if result.len() != expected_len {
        return Err(Error::Corruption("B+Tree blob length mismatch".into()));
    }
    Ok(result)
}

fn read_page(file: &mut File, page_id: u64, page_count: u64) -> Result<[u8; PAGE_SIZE]> {
    if page_id == 0 || page_id >= page_count {
        return Err(Error::Corruption(
            "B+Tree page pointer is out of range".into(),
        ));
    }
    let mut page = [0u8; PAGE_SIZE];
    file.seek(SeekFrom::Start(page_id * PAGE_SIZE as u64))?;
    file.read_exact(&mut page)?;
    if &page[..4] != PAGE_MAGIC || page[5..8] != [0, 0, 0] {
        return Err(Error::Corruption("invalid B+Tree page header".into()));
    }
    let expected = u32::from_le_bytes(page[8..12].try_into().unwrap());
    page[8..12].fill(0);
    if crc32c(&page) != expected {
        return Err(Error::Corruption("B+Tree page checksum mismatch".into()));
    }
    page[8..12].copy_from_slice(&expected.to_le_bytes());
    Ok(page)
}

fn take_u8(page: &[u8; PAGE_SIZE], offset: &mut usize) -> Result<u8> {
    Ok(take_bytes(page, offset, 1)?[0])
}

fn take_u32(page: &[u8; PAGE_SIZE], offset: &mut usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        take_bytes(page, offset, 4)?.try_into().unwrap(),
    ))
}

fn take_u64(page: &[u8; PAGE_SIZE], offset: &mut usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        take_bytes(page, offset, 8)?.try_into().unwrap(),
    ))
}

fn take_bytes<'a>(page: &'a [u8; PAGE_SIZE], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .filter(|end| *end <= PAGE_SIZE)
        .ok_or_else(|| Error::Corruption("truncated B+Tree page record".into()))?;
    let bytes = &page[*offset..end];
    *offset = end;
    Ok(bytes)
}

fn ensure_zero_padding(page: &[u8; PAGE_SIZE], offset: usize) -> Result<()> {
    if page[offset..].iter().any(|byte| *byte != 0) {
        return Err(Error::Corruption("nonzero B+Tree page padding".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempfile;

    #[test]
    fn publishes_copy_on_write_roots_and_recovers_latest_tree() {
        let mut file = tempfile().unwrap();
        let mut documents = BTreeMap::new();
        documents.insert("b".into(), Value::from(2));
        documents.insert("a".into(), Value::from("first"));
        documents.insert("k".repeat(5000), Value::from("long key"));
        let mut state = initialize(&mut file, &documents).unwrap();
        documents.insert("a".into(), Value::from("updated"));
        documents.remove("b");
        documents.insert("large".into(), Value::String("x".repeat(9000)));
        commit(&mut file, &mut state, &documents).unwrap();

        let (recovered, recovered_state) = recover(&mut file).unwrap();
        assert_eq!(recovered, documents);
        assert_eq!(recovered_state.generation, state.generation);
        assert!(recovered_state.root_page != 0);
    }

    #[test]
    fn detects_corrupt_tree_pages() {
        let mut file = tempfile().unwrap();
        let documents = BTreeMap::from([("key".into(), Value::from("value"))]);
        let state = initialize(&mut file, &documents).unwrap();
        file.seek(SeekFrom::Start(state.root_page * PAGE_SIZE as u64 + 100))
            .unwrap();
        file.write_all(&[0x80]).unwrap();
        assert!(matches!(recover(&mut file), Err(Error::Corruption(_))));
    }

    #[test]
    fn incomplete_root_publication_keeps_previous_generation() {
        let mut file = tempfile().unwrap();
        let documents = BTreeMap::from([("key".into(), Value::from("old"))]);
        let state = initialize(&mut file, &documents).unwrap();
        let old_generation = state.generation;
        let newer_documents = BTreeMap::from([("key".into(), Value::from("new"))]);
        let mut unpublished_pages = Vec::new();
        build_tree(&newer_documents, state.page_count, &mut unpublished_pages).unwrap();
        write_pages(&mut file, state.page_count, &unpublished_pages).unwrap();
        file.sync_data().unwrap();

        let failed_slot = ROOT_SLOTS_OFFSET + (1 - state.active_slot) * ROOT_SLOT_SIZE;
        file.seek(SeekFrom::Start(failed_slot as u64)).unwrap();
        file.write_all(&[0x01, 0x02, 0x03]).unwrap();
        file.sync_data().unwrap();
        let (recovered, recovered_state) = recover(&mut file).unwrap();
        assert_eq!(recovered_state.generation, old_generation);
        assert_eq!(recovered["key"], Value::from("old"));
    }
}

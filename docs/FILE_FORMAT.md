# SwiftDB file format v1

All integers are unsigned little-endian. The format is explicit and independent
of Rust's in-memory layout. The reader rejects unknown versions and malformed
complete records.

## File header (12 bytes)

| Offset | Width | Meaning |
|---:|---:|---|
| 0 | 4 | ASCII `SWDB` |
| 4 | 2 | Format version (`1`) |
| 6 | 2 | Reserved; zero in v1 |
| 8 | 4 | CRC32C of bytes 0 through 7 |

## Record frame

| Field | Width | Meaning |
|---|---:|---|
| Magic | 4 | ASCII `SWF1` |
| Type | 1 | Begin=1, Put=2, Delete=3, Commit=4 |
| Transaction ID | 8 | Monotonically increasing identifier |
| Payload length | 4 | Payload bytes; at most 16 MiB |
| Payload | variable | Type-specific |
| Checksum | 4 | CRC32C of frame header and payload |

A Put payload is a four-byte key length, UTF-8 key, then a compact JSON value.
A Delete payload is the UTF-8 key. Begin and Commit payloads must be empty.
The key length is limited to 1 MiB.

## Transaction/recovery semantics

Transactions are serialized within one process by the database mutex. Records
must occur as Begin, zero or more mutations, Commit. Recovery applies only
committed transactions. A short/incomplete final frame or complete transaction
missing its commit marker is discarded from its transaction start. A complete
frame with a bad checksum or invalid structure fails open with a corruption
error. After successful replay, subsequent writes append from the recovered
valid end.

CRC32C detects accidental corruption; it is not cryptographic authentication.
There is no encryption or defense against a maliciously modified database.
`sync_data` requests persistence from the operating system; the precise power
loss guarantees depend on platform and storage hardware.

## Evolution

Format changes require a new version and an explicit migration or compatibility
policy. Reserved bytes must remain zero in v1. Before stable use, add golden
format fixtures, migration tooling, compaction, and exhaustive crash-boundary
tests.

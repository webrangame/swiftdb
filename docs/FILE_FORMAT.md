# SwiftDB file formats

SwiftDB supports the original plaintext format (v1), legacy encrypted format
(v2), and current encrypted format (v3). New encrypted files use v3. Readers
reject unknown versions and malformed complete records. All formats use an
append-only transaction log.

## Format v1: plaintext

### File header (12 bytes)

| Offset | Width | Meaning |
|---:|---:|---|
| 0 | 4 | ASCII `SWDB` |
| 4 | 2 | Format version (`1`) |
| 6 | 2 | Reserved; zero in v1 |
| 8 | 4 | CRC32C of bytes 0 through 7 |

### Record frame

| Field | Width | Meaning |
|---|---:|---|
| Magic | 4 | ASCII `SWF1` |
| Type | 1 | Begin=1, Put=2, Delete=3, Commit=4 |
| Transaction ID | 8 | Monotonically increasing identifier |
| Payload length | 4 | Payload bytes; at most 16 MiB |
| Payload | variable | Type-specific |
| Checksum | 4 | CRC32C of frame header and payload |

A Put payload is a four-byte key length, UTF-8 key, then a compact JSON value.
A Delete payload is the UTF-8 key. Begin and Commit payloads are empty.

## Format v2: encrypted legacy

Format v2 uses XChaCha20-Poly1305 with a caller-provided 32-byte key. It is
readable and remains writable for compatibility, but does not detect complete
frame deletion or reordering.
The key is never written to the file. The operating system's cryptographic
random source supplies a fresh 192-bit nonce for the file header and each
record frame.

### File header (48 bytes)

| Offset | Width | Meaning |
|---:|---:|---|
| 0 | 4 | ASCII `SWDB` |
| 4 | 2 | Format version (`2`) |
| 6 | 2 | Reserved; zero in v2 |
| 8 | 24 | Random file identifier and header-authentication nonce |
| 32 | 16 | Poly1305 authentication tag for the header |

The header tag authenticates bytes 0 through 31 as associated data. An
incorrect key or modified header fails authentication before records are read.

### Encrypted record frame

| Field | Width | Meaning |
|---|---:|---|
| Magic | 4 | ASCII `SWE2` |
| Ciphertext length | 4 | Encrypted body plus 16-byte tag |
| Nonce | 24 | Random XChaCha20-Poly1305 nonce |
| Ciphertext | variable | Encrypted record type, transaction ID, and payload, followed by its tag |

The authenticated associated data is the random file identifier followed by
the complete frame header. Record types, transaction IDs, document keys, and
document values are encrypted and authenticated. The format does not pad
records: frame lengths, nonces, and total file size remain visible.

The encrypted plaintext payload limit remains 16 MiB per record. A complete
frame with a bad authentication tag fails open; it is not silently discarded.
As with v1, an incomplete trailing transaction is discarded during writable
recovery.

## Format v3: encrypted

Format v3 retains the v2 authenticated 48-byte file header and changes the
encrypted frame format to include a per-file sequence number.

| Field | Width | Meaning |
|---|---:|---|
| Magic | 4 | ASCII `SWE3` |
| Ciphertext length | 4 | Encrypted body plus 16-byte tag |
| Sequence | 8 | Zero-based, strictly increasing frame number |
| Nonce | 24 | Random XChaCha20-Poly1305 nonce |
| Ciphertext | variable | Encrypted record type, transaction ID, and payload, followed by its tag |

The authenticated associated data is the random file identifier followed by
the complete frame header, including the sequence number. Readers reject gaps,
duplicates, and reordered frames. The sequence number is visible. Record
types, transaction IDs, document keys, and document values remain encrypted.

## Transaction and recovery semantics

Transactions are serialized within one database handle and each open file is
held under an exclusive operating-system lock. Records must occur as Begin,
zero or more mutations, Commit. Recovery applies only committed transactions.
A short/incomplete final frame or complete transaction missing its commit
marker is discarded from its transaction start. In v3, recovery also resets
the next sequence number to that transaction's first frame. A complete frame
with invalid structure, a v1 checksum mismatch, or an encrypted authentication
or sequence failure returns an error. After successful writable recovery,
subsequent writes append from the recovered valid end.

CRC32C in v1 detects accidental corruption; it is not cryptographic
authentication. V2 and v3 use authenticated encryption. V3 additionally
detects complete frame deletion, insertion, and reordering. No format prevents
rollback to an older valid file or truncation of the final committed data
without an external freshness anchor. Operating-system file locks are
advisory and have not been validated on network filesystems or object stores.
`sync_data` requests persistence from the operating system; actual power-loss
guarantees depend on the platform and storage hardware.

On Unix, newly created database files request mode `0600`; the process umask
may make them more restrictive. Opening an existing file does not change its
permissions.

## Keys and migration

Keys must be uniformly random 32-byte values supplied by the application and
stored separately from the database, such as in an operating-system secret
store or a managed key service. SwiftDB does not derive keys from passwords,
store keys, rotate keys, or provide key recovery. Losing the key makes the
encrypted database unrecoverable.

`Database::open` and `Database.open` continue to create or open v1 plaintext
files. Use the explicit encrypted-open API for v3. Existing v2 files remain
v2 when opened for writing. Opening a plaintext file with the encrypted API,
or opening an encrypted file without its key, fails without converting the
file. The explicit plaintext-to-encrypted migration writes a new v3 destination
and leaves the source untouched; the destination must not already exist.

Format changes require a new version and an explicit compatibility policy.
Before stable use, add independent cryptographic review, encrypted backup and
restore tooling, key rotation, migration crash testing, and exhaustive
crash-boundary tests.

# Security status

SwiftDB v0.1 is experimental and has not received an independent security
review. Encryption at rest is opt-in. The default `Database::open` and
`Database.open` APIs continue to create plaintext files; use the explicit
encrypted-open APIs when database contents need protection at rest.

## Implemented

- Opt-in XChaCha20-Poly1305 authenticated encryption for v2/v3 record contents.
- Authentication of the encrypted file header and each record frame.
- Fresh nonces from the operating system's cryptographic random source.
- Per-frame sequence authentication in encrypted v3 to detect complete frame
  deletion, insertion, or reordering. Encrypted v2 remains readable for
  compatibility.
- Caller-supplied 32-byte keys, held in zeroizing storage by the Rust engine.
- Explicit, non-destructive migration from a plaintext database to a new
  encrypted destination.
- Exclusive operating-system file locks while a database is open.
- Restrictive `0600` permissions requested for newly created Unix database
  files; permissions of existing files are unchanged.
- Structural validation and recovery of incomplete trailing transactions.
- CRC32C checksums for accidental corruption detection in legacy v1 files.

## Not implemented

- Authentication or authorization for users, network clients, or services.
- Reliable locking on network filesystems, object stores, or platforms where
  advisory file locks are unsupported.
- Password-based key derivation, key storage, rotation, wrapping, or recovery.
- Encrypted backup tooling, secure erase, or privacy-preserving deletion.
- Protection against file deletion, rollback to an older copy, or truncation of
  the last committed data without an external freshness anchor.
- Independent cryptographic review or a hardened fuzzing/security-review
  process.

## Operational requirements

- Generate a uniformly random 32-byte key and keep it outside the database,
  source code, logs, and version control. Load it from an operating-system
  secret store or managed key service.
- The same key is required every time the database is opened. Losing it makes
  the encrypted database unrecoverable; storing it beside the database removes
  much of the protection.
- Encryption is opt-in. Existing plaintext files remain plaintext unless
  explicitly migrated to a new encrypted file. The source copy and its backups
  must be protected or securely retired separately.
- The encrypted format reveals frame lengths, nonces, sequence numbers, and
  total file size. Encryption does not protect data already present in process
  memory, swap, crash dumps, logs, backups, or filesystem snapshots.
- Only one process may own a database file; a competing open is rejected while
  the operating system honors the exclusive lock. Applications exposed to
  users or networks must implement authentication, authorization, input
  validation, rate limits, and appropriate operational controls themselves.
- Continue to use restrictive operating-system file permissions and encrypted
  storage/backup systems. At-rest encryption does not replace these controls.

Do not treat this experimental feature as a production security guarantee.
An independent review is required before a stable 1.0 release.

# Security status

SwiftDB v0.1 is experimental and stores documents in plaintext. Do not put
sensitive or production data in this version.

## Implemented

- Bounded record and key sizes.
- CRC32C checksums for accidental corruption detection.
- Structural validation during recovery.
- Explicit error on complete-frame checksum mismatch.
- A failed write poisons the open handle; reopen to recover.

## Not implemented

- Encryption at rest, authenticated metadata, key management, or secure erase.
- Inter-process file locking or protection from concurrent writers.
- Compaction or privacy-preserving deletion.
- A hardened fuzzing/security review process.

The database file is plaintext and must be protected using operating-system
permissions and encrypted storage. CRC32C is not an authenticity mechanism.
An independent security review is required before a stable 1.0 release.

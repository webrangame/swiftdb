# External security audit scope

SwiftDB v0.1.0 has not received an independent cryptographic or security
review. This document defines the minimum scope for a qualified external
reviewer. It is not an audit report and must not be presented as one.

## Cryptographic review

- XChaCha20-Poly1305 key size, nonce generation, uniqueness, and domain
  separation.
- File-header associated data, header authentication, version handling,
  reserved fields, and ciphertext framing.
- v3 frame sequence wrap, transaction-ID wrap, gaps, duplicates, deletion,
  insertion, reordering, and rollback behavior.
- v2 compatibility behavior and its weaker deletion/reordering guarantees.
- Key-zeroization coverage in Rust and native-language bindings.
- Key rotation, backup, restore, migration, and crash publication boundaries.

## Storage and crash review

- Recovery at every header, begin, mutation, commit, sync, and directory-sync
  boundary.
- Corruption handling for malformed lengths, truncated records, integer
  overflow, invalid UTF-8, invalid JSON, and invalid transaction state.
- Migration, key rotation, backup, restore, and compaction crash publication.
- Linux, macOS, Windows, and unsupported-network-filesystem behavior.
- Directory durability and atomic replacement behavior on every supported
  deployment platform.

## Delivery requirements

The auditor should deliver a dated report with methodology, findings, severity,
affected versions, reproducer details, and remediation verification. Findings
must be corrected and re-reviewed before SwiftDB claims a stable 1.0 release.
The external reviewer must publish or privately deliver their independent
conclusions; this repository cannot self-certify an audit.

# Changelog

This project follows semantic versioning once a stable public API is declared.
Before 1.0, breaking changes may occur and must be documented here.

## 0.2.1 - 2026-12-18

- Correct the Node.js package and sample README security notices to describe
  opt-in encryption and the current pre-1.0 status.

## 0.2.2 - 2026-12-18

- Fix Windows file-lock contention detection for concurrent database access.
- Align the generated Node.js native loader with the package version.

## 0.2.3 - 2026-12-19

- Add persistent indexes, copy-on-write page-tree compaction, and encrypted
  backup, restore, and key-rotation operations to the Rust and C APIs.
- Fix Windows durability handling for encrypted backup publication.
- Release remains blocked on successful cross-platform CI and an independent
  external cryptographic review.

## 0.2.0 - 2026-12-18

- Opt-in authenticated encryption for database records, plus explicit
  plaintext-to-encrypted migration, with sequenced encrypted frames and
  exclusive file locking.
- Encryption remains experimental; key rotation, indexes, validated
  network-filesystem locking, compaction, and B+Tree storage are not included.

## 0.1.0

- Initial Rust embedded JSON document database prototype.
- Append-only checksummed transaction log with recovery of incomplete tails.
- In-process typed CRUD and transaction APIs.
- Docker CLI and cross-platform Rust CI.

# Changelog

This project follows semantic versioning once a stable public API is declared.
Before 1.0, breaking changes may occur and must be documented here.

## 0.1.0 - Unreleased

- Initial Rust embedded JSON document database prototype.
- Append-only checksummed transaction log with recovery of incomplete tails.
- In-process typed CRUD and transaction APIs.
- Docker CLI and cross-platform Rust CI.
- No encryption, indexes, multi-process locking, compaction, or B+Tree yet.

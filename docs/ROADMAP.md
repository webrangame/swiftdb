# Roadmap

All capabilities below are planned unless explicitly implemented in the README.
Durations are engineering estimates, not delivery commitments.

| Phase | Deliverable | Acceptance gate |
|---|---|---|
| 0. Prototype (current) | Single-process append-only JSON database, collections, CRUD, field scans, CLI, recovery and tests | Collection CRUD, persistence and transaction tests pass |
| 1. Correctness | Property/fuzz tests, crash injection, format fixtures, file-lock validation | No lost acknowledged commits in supported test matrix |
| 2. Storage | Page abstraction, allocator, copy-on-write B+Tree, compaction | Integrity checker and recovery tests pass |
| 3. Query | Collections, indexes, query API, optimizer baseline | Correct indexed-vs-scan differential tests |
| 4. Security | Independent review of opt-in AEAD storage, key lifecycle, encrypted backup | Independent security review findings resolved |
| 5. Integrations | Stable Rust API, C ABI, Flutter bindings | Platform CI and package integration tests |
| 6. Release | Compatibility policy, benchmarks, docs, operational support | Release criteria met; no fabricated performance claims |

The Rust storage implementation and test harness are prerequisites for all later
phases. Cross-platform guarantees must be defined and tested per platform.

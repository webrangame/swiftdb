# Roadmap

All capabilities below are planned unless explicitly implemented in the README.
Durations are engineering estimates, not delivery commitments.

| Phase | Deliverable | Acceptance gate |
|---|---|---|
| 0. Prototype (complete) | Single-process append-only JSON database, collections, CRUD, field scans, CLI, recovery and tests | Collection CRUD, persistence and transaction tests pass |
| 1. Correctness (in progress) | Property/fuzz tests, crash injection, format fixtures, file-lock validation | No lost acknowledged commits in supported test matrix |
| 2. Storage (complete) | Copy-on-write B+Tree, page allocator, compaction, overflow pages, and secondary indexes | Compaction, recovery, corruption, and COW mutation tests pass |
| 3. Query | Collections, indexes, query API, optimizer baseline | Correct indexed-vs-scan differential tests |
| 4. Security (blocked) | Independent review of opt-in AEAD storage, key lifecycle, encrypted backup | External audit report accepted and all findings resolved |
| 5. Integrations | Stable Rust API, C ABI, Flutter bindings | Platform CI and package integration tests |
| 6. Release (in progress) | Compatibility policy, benchmarks, docs, platform CI, external audit handoff | Release criteria met; external audit report accepted |

The Rust storage implementation and test harness are prerequisites for all later
phases. Cross-platform guarantees must be defined and tested per platform.

# SwiftDB and SQLite benchmark

These are results from one local run, not a general performance claim or a
claim of feature parity with SQLite. The benchmark compares the Rust SwiftDB
API with SQLite through `rusqlite`; it does not measure the Node.js binding.

## Results

Run on 2026-12-18 with Criterion 0.5.1. The table reports operations per second;
parentheses show Criterion's lower and upper estimates from the same run.

| Workload | SwiftDB | SQLite |
| --- | ---: | ---: |
| 32 independent durable inserts | 2.915 K/s (2.808–3.038 K/s) | 501/s (401–649/s) |
| 1,000 inserts in one transaction | 288.8 K/s (228.0–372.3 K/s) | 219.2 K/s (173.5–310.9 K/s) |
| 1,000 warmed point reads | 2.553 M/s (1.872–3.758 M/s) | 467.3 K/s (461.6–471.2 K/s) |

SwiftDB's warm-read result reflects its current architecture: opening a database
loads all documents into an in-memory `BTreeMap`. SQLite serves the same
workload from its page cache and decodes JSON on each read. This is not a
cold-start or larger-than-memory comparison. The read figures should not be
interpreted as a general SQLite speed comparison.

## Method

- Both databases store the same JSON records: a sequence number, a boolean, and
  a 256-byte string payload. Records are looked up by ID.
- SwiftDB uses plaintext `Database::open`; SQLite uses a bundled SQLite 3.46.0
  build. Encryption is not included.
- SQLite uses a `WITHOUT ROWID` table with a primary key on ID, prepared
  statements prepared before timing and reused, rollback-journal mode
  (`DELETE`), and `synchronous=FULL`.
- Single-row writes issue 32 separate commits. SQLite runs each insert in
  autocommit mode; SwiftDB commits and calls `sync_data` for each insert.
- Transactional writes insert 1,000 records in one transaction and include the
  commit in the measured operation.
- Read tests seed 1,000 records before timing and read all IDs sequentially.
  Each ID is read once before measurement to warm both databases.
- Database creation, schema setup, seeding, and teardown are outside the timed
  sections. Each write sample uses a fresh database. Temporary database files
  are created under the current directory so they use the same local filesystem
  as the repository.
- Criterion used 20 samples, a 1-second warm-up, and a 3-second measurement
  time. Both write benchmarks had notable variance and outliers in this run,
  so those results are especially sensitive to machine activity. Use an
  otherwise idle machine for more comparable reruns.

## Environment

- Host: Intel Core Ultra 7 258V, Ubuntu 26.04.1, Linux 7.0.0-48-generic
- Storage: WD PC SN5000S NVMe on ext4
- Rust/Cargo: 1.100.1; GCC: 15.2.0
- SwiftDB Rust crate: 0.1.0; SQLite: 3.46.0

## Rerun

From the repository root, with Rust, Cargo, and a local C toolchain available:

```sh
CARGO_TARGET_DIR=target/benchmark-build cargo bench --bench sqlite_comparison -- \
  --sample-size 20 --measurement-time 3 --warm-up-time 1
```

The benchmark harness is in [`benches/sqlite_comparison.rs`](../benches/sqlite_comparison.rs).
It writes Criterion reports under `target/criterion`.

These microbenchmarks do not cover encrypted storage, indexed queries, scans,
concurrent clients, recovery time, large datasets, or other SQLite journal
modes. Filesystem and hardware sync semantics also affect the durability
results.

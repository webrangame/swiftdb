# SwiftDB

SwiftDB is an experimental embedded JSON document database written in Rust.
It currently provides collections, document IDs, typed CRUD, transactions,
top-level field equality scans, a small command-line interface, checksummed
v1-v3 append-only logs, and compacted v4 page storage. A versioned C ABI with
JSON messages lets native FFI clients in Python, Node.js, Go, PHP, Java, and
.NET use the same engine. A Python example is included, and the experimental Node.js SDK is
published as `@itranga/swiftdb-node` and documented in
[`bindings/node`](bindings/node/README.md). Other official per-language SDK
packages are not published yet. SwiftDB aims to provide familiar local
database persistence without SQL: collections and JSON documents replace
tables and rows. SwiftDB does not wrap SQLite. It is not production-ready:
encrypted storage is experimental and unaudited. Plaintext `compact()` writes
a v4 copy-on-write B+Tree; v1-v3 logs and encrypted compaction retain their
existing formats.

## Requirements

- Rust 1.85 or newer
- Docker 24+ (optional, for reproducible container builds)

## Local development

```sh
mkdir -p data
cargo test --workspace
cargo run -- ./data/app.swdb insert users user:1 '{"name":"Ada","active":true}'
cargo run -- ./data/app.swdb get users user:1
cargo run -- ./data/app.swdb find users active true
cargo run -- ./data/app.swdb list users
cargo run -- ./data/app.swdb delete users user:1
```

Rust applications can depend on the `swiftdb` crate directly. Other languages
can build and load the native ABI:

```sh
cargo build --locked --release -p swiftdb-ffi
```

See [`docs/INTEROP.md`](docs/INTEROP.md) for the shared C ABI contract and
language-specific integration guidance. The Python `ctypes` example is at
[`bindings/python/example.py`](bindings/python/example.py).
For operating-system setup, application integration, server deployment, and
production-readiness checks, see the
[`Integration and Deployment Guide`](docs/INTEGRATION_GUIDE.md).
The guide is also available as a
[PDF](docs/SwiftDB_Integration_Guide.pdf). A runnable Next.js App Router
example is in [`samples/nextjs-swiftdb`](samples/nextjs-swiftdb/README.md).

Documents are JSON values stored in named collections under caller-provided
IDs. The library accepts any `serde::Serialize` type when writing and any
`serde::de::DeserializeOwned` type when reading. Field equality queries scan
the selected collection; no secondary index or general query language exists.
The current implementation serializes access through one `Database` handle.
Clone that handle for concurrent use. SwiftDB holds an exclusive operating
system lock for the file; a competing independent open fails while the
filesystem honors advisory locks. Network filesystems are not validated.

## Docker

Build and run the test suite in the builder image:

```sh
docker build --target builder -t swiftdb-test .
docker compose build
```

Run the CLI against the mounted `./data` directory:

```sh
mkdir -p data
docker compose run --rm swiftdb app.swdb insert users user:1 '{"name":"Ada"}'
docker compose run --rm swiftdb app.swdb get users user:1
docker compose run --rm swiftdb app.swdb list users
```

Create `data/` on the host first so it is owned by your account and writable by
the container user. For a host account whose UID/GID is not 1000, set them when invoking Compose:
`SWIFTDB_UID=$(id -u) SWIFTDB_GID=$(id -g) docker compose run --rm swiftdb app.swdb list`.

## Durability and file format

Each transaction is encoded as begin, mutation records, and a commit marker.
Plaintext records carry CRC32C checksums; encrypted records use authenticated
encryption. A successful write is acknowledged only after the commit marker is
written and `File::sync_data` succeeds. Recovery replays committed transactions
and truncates an incomplete or uncommitted tail; integrity failures in complete
frames are errors, not silently discarded data.
Actual durability remains subject to filesystem, operating-system, and hardware
semantics.

The format uses versioned file headers and framed records in little-endian
encoding. JSON is the document value encoding; no Rust struct memory layout is
persisted. See `docs/FILE_FORMAT.md`.

## API example

```rust
use serde::{Deserialize, Serialize};
use swiftdb::Database;

#[derive(Deserialize, Serialize)]
struct Task {
    title: String,
    done: bool,
}

fn main() -> swiftdb::Result<()> {
    let db = Database::open("tasks.swdb")?;
    let tasks = db.collection("tasks")?;
    tasks.insert("task:1", &Task { title: "Ship prototype".into(), done: false })?;
    let task: Option<Task> = tasks.get("task:1")?;
    let completed = tasks.find_by("done", &serde_json::json!(true))?;
    println!("found task: {}", task.is_some());
    println!("completed tasks: {}", completed.len());
    Ok(())
}
```

## Node.js (npm)

SwiftDB includes an experimental, typed Node.js SDK backed by a Rust
Node-API add-on. Its database methods are asynchronous, and published releases
include prebuilt binaries for Linux x64 (glibc), macOS x64/arm64, and Windows
x64 (MSVC). Installing the package does not require Rust or a C compiler.

Install it in your Node.js project:

```sh
npm install @itranga/swiftdb-node
```

Save this example as `app.mjs` and run it with Node.js 20.9 or newer:

```js
import { Database } from "@itranga/swiftdb-node";

const db = await Database.open("./data/app.swdb");

try {
  const users = db.collection("users");
  await users.insert("user:1", { name: "Ada", active: true });

  const user = await users.get("user:1");
  const activeUsers = await users.find("active", true);

  console.log(user);
  console.log(activeUsers);
} finally {
  await db.close();
}
```

`Database.open` creates the parent directory when needed. Documents are stored
as JSON, and `find` scans a collection for top-level field equality; it does
not use a secondary index. Keep each database file on persistent local storage
and open it from one process at a time; a competing open is rejected while the
filesystem honors the OS lock. See the
[Node.js SDK guide](bindings/node/README.md) for the full API, platform
requirements, and build instructions.

For encryption at rest, use `Database.openEncrypted(path, key)` with a
uniformly random 32-byte key loaded from a secret manager. Keep the key
separate from the database; losing it makes the data unrecoverable. Existing
plaintext databases can be copied to a new encrypted file with
`Database.migrateToEncrypted`. Encryption does not provide application
authentication or authorization, and it has not received an independent
security review.

## Benchmark summary

A local Rust API comparison with SQLite, run on 2026-12-18, measured:

| Workload | SwiftDB | SQLite |
| --- | ---: | ---: |
| 32 independent durable inserts | 2.915 K/s | 501/s |
| 1,000 inserts per transaction | 288.8 K/s | 219.2 K/s |
| 1,000 warmed point reads | 2.553 M/s | 467.3 K/s |

These are workload- and machine-specific microbenchmark results, not a general
performance or feature-parity claim. SwiftDB loads documents into memory when
opened, so the warmed-read result is not comparable to cold-start or
larger-than-memory workloads. See the [full benchmark report](docs/BENCHMARKS.md)
for methodology, environment, uncertainty ranges, and limitations.

## Project status

This repository remains an experimental implementation, not a claim of feature
parity with SQLite or other mature databases. It now includes explicit
in-memory secondary indexes and offline compact, backup, restore, and key
rotation tools, and a plaintext copy-on-write B+Tree format. An independent
security audit and the remaining correctness/release gates are still required.
See `docs/ROADMAP.md` and `docs/SECURITY.md`.

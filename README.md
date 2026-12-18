# SwiftDB

SwiftDB is an experimental embedded JSON document database written in Rust.
It currently provides collections, document IDs, typed CRUD, transactions,
top-level field equality scans, a small command-line interface, and a
checksummed append-only transaction log. A versioned C ABI with JSON messages
lets native FFI clients in Python, Node.js, Go, PHP, Java, and .NET use the
same engine. A Python example is included, and an unpublished experimental
Node.js package is documented in [`bindings/node`](bindings/node/README.md).
Other official per-language SDK packages are not published yet. It aims to
provide familiar local database persistence without SQL: collections and JSON
documents replace tables and rows. SwiftDB does not wrap SQLite. It is not yet
production-ready: encryption, indexed queries, multi-process locking,
compaction, and a copy-on-write B+Tree are not implemented.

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
Clone that handle for concurrent use; do not open the same file through
independent Rust handles or another process.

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
Records carry CRC32C checksums. A successful write is acknowledged only after
the commit marker is written and `File::sync_data` succeeds. Recovery replays
committed transactions and truncates an incomplete or uncommitted tail; a
checksum failure in a complete frame is an error, not silently discarded data.
Actual durability remains subject to filesystem, operating-system, and hardware
semantics.

The current format uses a versioned 12-byte file header and framed records in
little-endian encoding. JSON is the document value encoding; no Rust struct
memory layout is persisted. See `docs/FILE_FORMAT.md`.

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

## Project status

This repository is an initial implementation, not a claim of feature parity
with SQLite or other mature databases. See `docs/ROADMAP.md` for the staged
engineering plan and `docs/SECURITY.md` for current security limitations.

## Publishing on GitHub

The project has not been published yet. Create an **empty public** GitHub
repository named `swiftdb` (do not initialize it with another README, license,
or gitignore; this local project already has those files), then connect this
folder to that repository:

```sh
git init -b main
git add .
git commit -m "Initial SwiftDB Rust document database"
git remote add origin https://github.com/<YOUR-USERNAME>/swiftdb.git
git push -u origin main
```

Replace `<YOUR-USERNAME>` with your GitHub account. The project includes both
complete license texts and declares `MIT OR Apache-2.0`. Then enable branch
protection for `main` and require the Rust CI checks before merging. See
`docs/GITHUB_RELEASE.md`.

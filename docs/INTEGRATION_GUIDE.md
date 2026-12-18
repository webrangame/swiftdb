# SwiftDB Integration and Deployment Guide

This guide explains how to add SwiftDB to a new application, build the native
library for an operating system, and deploy it in a server or container.

> **Project status:** SwiftDB is an experimental v0.1 database. Linux Docker
> builds, the Rust API, the C ABI, and the Python `ctypes` example have been
> exercised. Windows and macOS builds are configured in CI but must be
> confirmed by running the published workflow. Android, iOS, WebAssembly,
> network-filesystem locking, and most official language SDK packages are not
> currently supported. Encryption at rest is experimental and opt-in. SwiftDB
> takes an exclusive OS file lock where supported; network filesystems are not
> validated.

## Contents

- [Choose an integration method](#1-choose-an-integration-method)
- [Build for your operating system](#2-build-for-your-operating-system)
- [Add SwiftDB to an application](#3-add-swiftdb-to-an-application)
- [Deploy on a server or in Docker](#4-deploy-on-a-server-or-in-docker)
- [Release and operations checklist](#5-release-and-operations-checklist)
- [Known limitations](#known-limitations)

## 1. Choose an integration method

| Application | Recommended integration |
|---|---|
| Rust | Use the `swiftdb` crate directly |
| Python | Load the native library with `ctypes`; use the included example |
| Node.js | Use the published `@itranga/swiftdb-node` SDK; use the C ABI for custom FFI |
| Go | Call the C ABI using cgo |
| PHP | Call the C ABI using PHP FFI |
| Java | Call the C ABI using JNA or JNI |
| .NET | Call the C ABI using P/Invoke |
| Other native language | Use the C ABI in `bindings/c/include/swiftdb.h` |

Non-Rust integrations use the same Rust engine through a **versioned C ABI**
and UTF-8 JSON messages. They do not run a SwiftDB server or communicate over
HTTP. A Python example and the Node.js SDK are included; other
language-specific SDKs are not published yet.

## 2. Build for your operating system

Build the shared library on the same OS and CPU architecture as the application
that will load it:

```sh
cargo build --locked --release -p swiftdb-ffi
```

Artifacts are created under `target/release`:

| Platform | Shared library |
|---|---|
| Linux | `libswiftdb_ffi.so` |
| macOS | `libswiftdb_ffi.dylib` |
| Windows | `swiftdb_ffi.dll` |

The crate also builds a platform-specific static library. Use a matching target
triple and native linker; installing a Rust target alone does not install the
operating system's C linker or SDK.

### Linux

Install Rust 1.85 or newer and a native C build toolchain (for example,
`build-essential` on Debian/Ubuntu). Then run the build command above. For
musl-based deployments, build and test specifically for the chosen musl target;
do not assume a glibc `.so` is compatible with musl.

### Windows

Install Rust 1.85 or newer using the MSVC toolchain and install Visual Studio
Build Tools with the C++ build tools and Windows SDK. Build from a matching
architecture developer environment. Ship `swiftdb_ffi.dll` with the
application, following the host language's native library search rules.

### macOS

Install Rust 1.85 or newer and Xcode Command Line Tools. Build natively for
Apple Silicon or Intel. If distributing a universal application, build and
test both architectures and package the compatible slices using the normal
Apple tooling.

### Android, iOS, and WebAssembly

These are not supported release targets yet. Do not copy a desktop library
into a mobile or browser application. Android NDK/JNI packaging, iOS
frameworks, and browser storage require separate platform implementations and
validation.

## 3. Add SwiftDB to an application

### Rust application

For development in a local checkout, add a path dependency:

```toml
[dependencies]
swiftdb = { path = "../SwiftDB" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

When SwiftDB is published and tagged, use the actual GitHub URL and release
tag instead of the local path. No crates.io release or GitHub release is
available yet.

Example:

```rust
use serde::{Deserialize, Serialize};
use swiftdb::Database;

#[derive(Debug, Deserialize, Serialize)]
struct User {
    name: String,
    active: bool,
}

fn main() -> swiftdb::Result<()> {
    std::fs::create_dir_all("./data")?;
    let database = Database::open("./data/app.swdb")?;
    let users = database.collection("users")?;

    users.insert(
        "user-001",
        &User {
            name: "Ada".into(),
            active: true,
        },
    )?;

    let user: Option<User> = users.get("user-001")?;
    println!("user exists: {}", user.is_some());
    Ok(())
}
```

The application must create the parent directory before opening a database
file. Clone one `Database` handle to share it between threads. Independent
opens are rejected while the operating system honors SwiftDB's exclusive file
lock.

### Python, Node.js, Go, PHP, Java, and .NET

1. Build `swiftdb-ffi` for the target OS and architecture.
2. Package the matching shared library with the application and include the
   declarations in `bindings/c/include/swiftdb.h`.
3. Use the language's FFI package to call `swiftdb_open`,
   `swiftdb_call`, `swiftdb_close`, and `swiftdb_string_free`.
4. Parse the returned JSON envelope and treat `ok: false` as an error.
5. Free every non-null response exactly once with `swiftdb_string_free`,
   including responses for failed operations. Close every successful open.

Run the tested Python example on Linux after building the library:

```sh
mkdir -p data
python3 bindings/python/example.py \
  target/release/libswiftdb_ffi.so \
  ./data/app.swdb
```

On macOS or Windows, pass the corresponding `.dylib` or `.dll` path. Consult
[`INTEROP.md`](INTEROP.md) for request schemas and language-specific FFI
recommendations.

### Next.js App Router sample

A runnable Next.js sample is provided in
[`samples/nextjs-swiftdb`](../samples/nextjs-swiftdb/README.md). It uses Koffi
to call the C ABI from Node.js API routes; the browser never loads the native
library or opens the database file. Follow the sample README to build the
matching native library, configure its path, and start the application.

The sample is for single-process, self-hosted Node.js use. Its API has no
authentication, and a second process cannot share the same database file.
FFI calls are synchronous and block Node.js's event loop. The sample uses the
plaintext `swiftdb_open` API. For sensitive data,
open an encrypted database with `swiftdb_open_encrypted` and keep its 32-byte
key in an application secret store. Add access controls before exposing
application routes publicly; encryption does not provide authentication or
authorization.

### JSON command examples

Insert a document:

```json
{"op":"insert","collection":"users","id":"user-001","document":{"name":"Ada","active":true}}
```

Read and query:

```json
{"op":"get","collection":"users","id":"user-001"}
{"op":"find","collection":"users","field":"active","value":true}
```

Group writes atomically:

```json
{
  "op":"transaction",
  "operations":[
    {"op":"insert","collection":"users","id":"user-002","document":{"name":"Grace"}},
    {"op":"replace","collection":"settings","id":"theme","document":{"value":"dark"}}
  ]
}
```

The complete operation and response schema is documented in
[`INTEROP.md`](INTEROP.md).

## 4. Deploy on a server or in Docker

SwiftDB is an **embedded database library**, not a database daemon. There is no
SwiftDB port, listener, remote protocol, authentication service, or
multi-tenant server process. The host application opens a local database file
and exposes its own application API if remote clients need access.

### Server deployment model

1. Choose one application process as the owner of the database file.
2. Store the file on that host's persistent local disk.
3. Let other services access data through the owning application—not by
   mounting and opening the same database file from multiple processes.
4. For horizontally scaled applications, give each instance a separate local
   database and synchronize through an application/backend design. SwiftDB
   does not provide replication or synchronization.
5. Keep the process running as the least-privileged OS user that needs access
   to the database directory.

Do not place a live database file on a shared/network filesystem or cloud
object store. SwiftDB has not validated locking, flush, or crash behavior on
those filesystems.

### Docker CLI

The repository's Compose service runs the CLI for one command at a time; it
does not start a long-running database service:

```sh
mkdir -p data
docker compose build
SWIFTDB_UID="$(id -u)" SWIFTDB_GID="$(id -g)" \
  docker compose run --rm swiftdb app.swdb insert users user-001 '{"name":"Ada"}'
SWIFTDB_UID="$(id -u)" SWIFTDB_GID="$(id -g)" \
  docker compose run --rm swiftdb app.swdb get users user-001
```

The host `data/` directory is mounted into `/data`; it must be writable by the
container UID/GID. The container runs as a non-root user. Keep this volume
persistent across container replacement. Do not mount it into multiple active
SwiftDB processes.

To embed SwiftDB in a Node/Python/Java/etc. server container, build the native
library for the container's OS/architecture and package it with the server.
The CLI image is not a language SDK image and does not include Node, Python,
PHP, Java, Go, or .NET runtimes.

### Native library loading

Use the platform's standard native-library deployment mechanism:

- Linux: package the `.so` in an application-owned directory and configure
  the loader path or runtime search path. `LD_LIBRARY_PATH` is useful for
  local testing, but avoid relying on a developer's shell configuration in
  production.
- macOS: package the `.dylib` and configure the application's `@rpath` or
  framework search path.
- Windows: package the `.dll` beside the application executable or in a
  controlled DLL search directory.

Never copy a library built for one OS or CPU architecture to another.

## 5. Release and operations checklist

- [ ] Build and test on the exact OS, CPU architecture, and libc/runtime used
      in deployment.
- [ ] Pin the SwiftDB source to a reviewed commit or release tag and commit
      the application's `Cargo.lock`.
- [ ] Keep the database path in a persistent, access-controlled directory.
- [ ] Ensure only one process owns a given database file; test file-lock
      behavior on the deployment filesystem.
- [ ] Handle both transport-level failures (null response pointer) and
      `{"ok":false,...}` error envelopes.
- [ ] Free all SwiftDB response strings and close all successful handles.
- [ ] Stop the owning application before copying a database file; online
      backup and restore tools are not implemented.
- [ ] For migration, require SwiftDB to publish a complete destination atomically;
      verify no temporary `.swiftdb-migration-*` files remain after failure.
- [ ] Use the encrypted-open API for sensitive data and keep its 32-byte key
      outside the database, source code, and backups.
- [ ] Treat plaintext source files and backups as sensitive after migration;
      the encrypted copy does not erase the original or older copies.
- [ ] Review the experimental encryption format and test key recovery before
      relying on it for important data.
- [ ] Do not claim production security, high availability, multi-process
      access, or benchmark performance without validation.
- [ ] Test restart and recovery behavior on the deployment filesystem before
      storing important data.

## Known limitations

- Documents are held in memory after startup; there is no page cache or
  bounded-memory query engine.
- Queries are collection scans for top-level equality only; secondary indexes,
  joins, and a general query language are absent.
- Legacy v1-v3 logs grow with updates and deletes until offline compaction.
  Plaintext `compact()` rewrites them to the v4 page tree; encrypted
  compaction retains v3.
- Encryption at rest is opt-in and has not been independently reviewed; there
  is no key rotation, replication, online backup, validated network-filesystem
  locking, or remote server mode.
- A successful `sync_data` is subject to the operating system, filesystem, and
  storage hardware's durability semantics.
- The ABI is version 1 and pre-1.0; compatibility changes will be versioned
  before a stable release.

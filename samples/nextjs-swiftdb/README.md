# SwiftDB with Next.js

This runnable Next.js App Router sample uses SwiftDB through its native C ABI.
The browser talks to API routes; only the Node.js server loads the native
library or opens the database file.

> **Experimental:** SwiftDB is an early-stage, pre-1.0 database. This sample is
> for local development and single-process, self-hosted Node.js deployments.
> The API has no authentication or authorization and must not be exposed
> publicly as-is.

## Requirements

- Node.js 20.9 or later and npm
- Rust toolchain and a C linker for building SwiftDB
- A native SwiftDB FFI library built for the same operating system and CPU
  architecture as the Next.js server

## Build and run

From the repository root, build the shared library:

```sh
cargo build --locked --release -p swiftdb-ffi
```

In this sample directory, configure the local paths, install dependencies, and
start the development server:

```sh
cp .env.example .env.local
npm ci
npm run dev
```

Open <http://localhost:3000>. The default Linux library path in `.env.example`
points to the release artifact in this repository. For another platform, set
`SWIFTDB_LIBRARY_PATH` to the platform's built library, for example
`libswiftdb_ffi.dylib` on macOS or `swiftdb_ffi.dll` on Windows. The path may be
absolute or relative to this sample directory.

`SWIFTDB_PATH` selects the database file and is also resolved relative to this
directory unless it is absolute. The sample creates its parent directory
automatically. Keep the database file on persistent storage when deploying.

For a production-mode local check:

```sh
npm run build
npm run start
```

## API

- `GET /api/users` — list documents
- `POST /api/users` — insert or replace a document with `{ "id": "...", "document": { "name": "...", "active": true } }`
- `GET /api/users/{id}` — get a document
- `PUT /api/users/{id}` — update an existing document
- `DELETE /api/users/{id}` — delete a document

## Deployment and safety

- Keep all imports of `swiftdb.server.ts` inside Node.js server components or
  Node.js route handlers. Do not import it into a Client Component or use the
  Edge runtime.
- The native library must match the server OS and architecture. Build or
  provide it as part of the server image; do not copy a library built for a
  different platform.
- Run one application process against a database file. SwiftDB v0.1 does not
  use one application process per database file. SwiftDB's exclusive OS lock
  rejects competing opens where supported; do not mount a database file into
  multiple Next.js workers, containers, or serverless instances.
- FFI calls are synchronous and block the Node.js event loop. This sample is
  for small local workloads, not latency-sensitive or high-throughput traffic.
- This sample opens a plaintext database. For sensitive data, use the
  encrypted-open C API and keep its 32-byte key in an application secret
  store. Encryption does not provide API authentication or authorization.
- Protect the API with authentication and authorization before any public
  deployment. Use suitable backups and access controls for database files.
- Read the [integration guide](../../docs/INTEGRATION_GUIDE.md) and
  [language interop notes](../../docs/INTEROP.md) for platform and ABI details.

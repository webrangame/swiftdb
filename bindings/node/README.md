# `@itranga/swiftdb-node`

Typed Node.js bindings for SwiftDB. The package uses a Rust Node-API add-on
backed by SwiftDB's existing C ABI. Database operations run in Node's libuv
worker pool, so synchronous storage work does not block the JavaScript event
loop.

> **Experimental:** SwiftDB is an early-stage, pre-1.0 database. `Database.open`
> stores data in plaintext by default; use `Database.openEncrypted` with a
> securely managed 32-byte key for authenticated encryption at rest. Encryption
> has not been independently audited. SwiftDB takes an exclusive OS file lock
> where supported; use one process per database file. Encryption does not
> provide application authentication or authorization, which public services
> must implement separately.

## Install

```sh
npm install @itranga/swiftdb-node
```

Published releases include prebuilt Node-API binaries for the supported
platforms. Consumers do not need Rust or a C compiler.

## Quick start

```ts
import { Database } from "@itranga/swiftdb-node";

interface User {
  name: string;
  active: boolean;
}

const db = await Database.open("./data/app.swdb");
try {
  const users = db.collection<User>("users");
  await users.insert("user-1", { name: "Ada", active: true });

  const user = await users.get("user-1");
  console.log(user);
} finally {
  await db.close();
}
```

`Database.open` creates the parent directory when needed. Collection methods
include `insert`, `replace`, `update`, `get`, `delete`, `list`, and `find`.
Calls are asynchronous and serialized per database handle.

## Encrypted storage

Encrypted databases require a uniformly random 32-byte key supplied by your
application. Store that key separately from the database, such as in an
operating-system secret store or managed key service. Do not commit it, put it
in the database, or generate a new key each time the application starts.
Losing the key makes the database unrecoverable.

This example reads a base64-encoded key supplied by the deployment
environment. In production, provide it through your secret-management system:

```ts
import { Buffer } from "node:buffer";
import { Database, ENCRYPTION_KEY_SIZE } from "@itranga/swiftdb-node";

const encodedKey = process.env.SWIFTDB_KEY_BASE64;
if (!encodedKey) {
  throw new Error("SWIFTDB_KEY_BASE64 is required");
}

const key = Buffer.from(encodedKey, "base64");
if (key.length !== ENCRYPTION_KEY_SIZE) {
  throw new Error(`SwiftDB keys must contain ${ENCRYPTION_KEY_SIZE} bytes`);
}

const db = await Database.openEncrypted("./data/private.swdb", key);
try {
  const users = db.collection<{ email: string }>("users");
  await users.insert("user-1", { email: "ada@example.com" });
} finally {
  await db.close();
  key.fill(0);
}
```

Encryption is opt-in. Existing plaintext databases are not changed when opened
with `openEncrypted`; migrate them explicitly to a new destination:

```ts
await Database.migrateToEncrypted(
  "./data/app.swdb",
  "./data/app.encrypted.swdb",
  key,
);
```

The migration refuses to overwrite an existing destination and leaves the
plaintext source untouched. Verify the encrypted copy before switching the
application to it, then protect or securely retire the plaintext source and
its backups. See the [security notes](../../docs/SECURITY.md) for limitations.

## Platform support

The initial native build targets are Linux x64 (glibc), macOS x64, macOS
arm64, and Windows x64 (MSVC). Other operating systems, CPU architectures,
Linux musl, mobile, and WebAssembly are not supported by this package yet.

Use one process per database file. Competing opens fail while the OS honors the
exclusive lock; network filesystems are not validated. Keep the file on
persistent local storage. See the
[SwiftDB integration guide](https://github.com/webrangame/swiftdb/blob/main/docs/INTEGRATION_GUIDE.md)
for the current engine limitations. File encryption does not replace
authentication, authorization, or secure key management.

## Build and test from source

Maintainers need Node.js 20.9+, npm, Rust 1.88+, and the platform's native
linker:

```sh
npm ci
npm test
```

The native addon calls the versioned SwiftDB C ABI; see
[`../c/README.md`](../c/README.md) for the language-neutral ABI details.

## Publishing

Releases are built and runtime-tested on Linux x64, macOS x64/arm64, and
Windows x64 by `.github/workflows/node.yml`. To publish, configure npm Trusted
Publishing for the `webrangame/swiftdb` repository and the `Node.js package`
workflow, then push a tag matching `v` plus the version in `package.json`. The
workflow publishes the platform packages first and the root package second; it
does not store a long-lived npm token.

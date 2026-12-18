# `@itranga/swiftdb-node`

Typed Node.js bindings for SwiftDB. The package uses a Rust Node-API add-on
backed by SwiftDB's existing C ABI. Database operations run in Node's libuv
worker pool, so synchronous storage work does not block the JavaScript event
loop.

> **Experimental:** SwiftDB is version 0.1. Database files are plaintext, and
> one process must own each database file. Do not store sensitive data or use
> this package for a public service without adding application-level access
> controls.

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

## Platform support

The initial native build targets are Linux x64 (glibc), macOS x64, macOS
arm64, and Windows x64 (MSVC). Other operating systems, CPU architectures,
Linux musl, mobile, and WebAssembly are not supported by this package yet.

Do not open one database file from multiple processes, containers, or
serverless instances. Keep the file on persistent local storage. See the
[SwiftDB integration guide](https://github.com/webrangame/swiftdb/blob/main/docs/INTEGRATION_GUIDE.md)
for the current engine limitations.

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
workflow, then push a version tag matching `package.json` (for example
`v0.1.0`). The workflow publishes the platform packages first and the root
package second; it does not store a long-lived npm token.

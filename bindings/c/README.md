# SwiftDB C ABI

This crate exposes the Rust database through a small versioned C ABI. It is the
language-neutral integration point for runtimes that support native libraries.
The stable boundary uses UTF-8 JSON strings, `uint64_t` handles, and no
language-specific Rust types.

## Build

```sh
cargo build --locked --release -p swiftdb-ffi
```

Artifacts are written to `target/release`:

- Linux: `libswiftdb_ffi.so`
- macOS: `libswiftdb_ffi.dylib`
- Windows: `swiftdb_ffi.dll`
- Static library: platform-specific `libswiftdb_ffi.a` or `.lib`

Include [`include/swiftdb.h`](include/swiftdb.h) and link/load the library for
the target operating system and CPU architecture. The ABI is synchronous;
database work runs on the calling thread.

## Lifetime and ownership

- `swiftdb_open` and `swiftdb_call` return JSON response strings.
- Free every non-null response exactly once with `swiftdb_string_free`.
- Close every successful open with `swiftdb_close`.
- Repeated opens of the same normalized path share a handle and are
  reference-counted; close once for each successful open.
- Handles are process-local and must not be persisted or used in another process.
- Input C strings must be NUL-terminated UTF-8.

## Encrypted databases

`swiftdb_open` continues to open plaintext databases. Use
`swiftdb_open_encrypted` to open or create an encrypted database; it requires
exactly `SWIFTDB_ENCRYPTION_KEY_SIZE` (32) key bytes. The caller must generate
and store the key outside the database. Do not pass passwords directly as
keys.

Use `swiftdb_migrate_to_encrypted` to copy a plaintext database into a new
encrypted file. The destination must not exist, and the migration leaves the
source unchanged. If migration fails after creating the destination, remove
that incomplete destination before retrying.

Opening an encrypted file without its key, or opening a plaintext file with
the encrypted API, returns an error; SwiftDB never silently converts formats.
See [`docs/FILE_FORMAT.md`](../../docs/FILE_FORMAT.md) and
[`docs/SECURITY.md`](../../docs/SECURITY.md) for key handling and format details.

Errors use the same JSON envelope as successful results. No Rust panic is
allowed to unwind across the ABI. ABI version 1 is pre-1.0 and may change with
explicit versioning before SwiftDB 1.0.

See [`docs/INTEROP.md`](../../docs/INTEROP.md) for request schemas and
language-specific integration guidance.

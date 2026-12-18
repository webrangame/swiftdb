# Multi-language integration

SwiftDB's Rust API is the native API. Other languages use the same
versioned C ABI and JSON command protocol; they do not need Rust bindings or a
server. Build a native library for the consumer's OS and CPU, load it with the
language's FFI mechanism, and exchange UTF-8 JSON.

## Build and load

```sh
cargo build --locked --release -p swiftdb-ffi
```

Use the C declarations in [`bindings/c/include/swiftdb.h`](../bindings/c/include/swiftdb.h).
The functions are:

```c
uint32_t swiftdb_abi_version(void);
char *swiftdb_open(const char *path_utf8);
char *swiftdb_open_encrypted(const char *path_utf8,
                             const uint8_t *key,
                             size_t key_len);
char *swiftdb_migrate_to_encrypted(const char *source_path_utf8,
                                   const char *destination_path_utf8,
                                   const uint8_t *key,
                                   size_t key_len);
char *swiftdb_call(uint64_t handle, const char *request_json_utf8);
char *swiftdb_close(uint64_t handle);
void swiftdb_string_free(char *response);
```

Every `char *` returned by SwiftDB must be freed exactly once with
`swiftdb_string_free`, including errors. `open`, `call`, and `close` return
`{"ok":true,"result":...}` or `{"ok":false,"error":"..."}`. A successful open
returns a numeric, process-local handle in `result.handle`. Close each
successful open once. Calls are synchronous. Do not retain or serialize
handles across process runs.

`swiftdb_open` uses the plaintext format. For encryption at rest, call
`swiftdb_open_encrypted` with exactly 32 uniformly random key bytes. Keep the
key outside the database and store it in an application secret store. The
explicit `swiftdb_migrate_to_encrypted` operation writes to a new destination,
refuses to overwrite an existing destination, and leaves its plaintext source
unchanged. If migration fails after creating the destination, remove the
incomplete destination before retrying. Encrypted files must be reopened with
the same key; wrong keys and modified records fail authentication.

## Request contract

All document values and query values are JSON. Collection queries currently
support top-level equality scans only; there are no secondary indexes, joins,
or SQL execution.

```json
{"op":"insert","collection":"users","id":"u1","document":{"name":"Ada"}}
{"op":"replace","collection":"users","id":"u1","document":{"name":"Ada"}}
{"op":"update","collection":"users","id":"u1","document":{"name":"Ada Lovelace"}}
{"op":"get","collection":"users","id":"u1"}
{"op":"delete","collection":"users","id":"u1"}
{"op":"list","collection":"users"}
{"op":"find","collection":"users","field":"active","value":true}
```

`insert` fails if the ID already exists. `replace` creates or replaces.
`update` replaces only when the ID exists and returns `{"updated":true|false}`.
`get` returns
`{"found":true,"document":...}` or `{"found":false,"document":null}`.
`delete` returns `{"deleted":true|false}`. `list` and `find` return arrays of
`{"id":...,"document":...}`.

Mutations can be grouped into one atomic transaction:

```json
{
  "op":"transaction",
  "operations":[
    {"op":"insert","collection":"users","id":"u1","document":{"name":"Ada"}},
    {"op":"replace","collection":"settings","id":"theme","document":{"value":"dark"}},
    {"op":"delete","collection":"users","id":"u2"}
  ]
}
```

If any operation fails, none of the batch is committed. A successful result
contains one result object per operation.

## Language support

The ABI is language-neutral. Use each ecosystem's ordinary native interop:

| Language | Recommended integration |
|---|---|
| Rust | Depend on the `swiftdb` crate directly; use `swiftdb-ffi` only when a C ABI is required |
| Python | Built-in `ctypes`; runnable example: [`bindings/python/example.py`](../bindings/python/example.py) |
| Node.js | Koffi or another maintained Node FFI package; declare returned strings as pointers and release them through `swiftdb_string_free` |
| Go | cgo with `swiftdb.h`; free input strings with `C.free` and SwiftDB output strings with `swiftdb_string_free` |
| PHP | PHP FFI with the provided header; enable FFI in the PHP runtime configuration |
| Java | JNA or JNI; represent `uint64_t` as a Java `long`, and `char *` results as native pointers |
| .NET | P/Invoke with `CallingConvention.Cdecl`; represent handles as `ulong`, response pointers as `IntPtr`, and free them with the exported function |

Language-specific wrappers can expose idiomatic classes, exceptions, and async
facades while calling this same contract. The ABI does not make the synchronous
storage engine asynchronous; callers should schedule blocking operations on an
appropriate worker thread. These are supported integration paths, not separate
officially published SDK packages; the Python sample is currently the only
language wrapper shipped in this repository.

## Platform artifacts and limitations

The C ABI crate can produce `.so`, `.dylib`, `.dll`, and static-library outputs
for supported Rust targets. A native binary must be built and distributed for
each OS/CPU target; a Linux library cannot be loaded by Windows or macOS.
Mobile packaging, WebAssembly, and most language packages are not yet
implemented. Plaintext storage remains available for compatibility; use the
encrypted-open function when files need encryption at rest. Encryption does
not add user authentication, authorization, shared multi-process access, key
recovery, or secure deletion. SwiftDB takes an exclusive OS file lock to reject
competing opens; the lock is advisory and network filesystems are not
validated. See [`docs/SECURITY.md`](SECURITY.md) for operational limitations.

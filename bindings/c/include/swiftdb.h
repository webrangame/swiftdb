#ifndef SWIFTDB_H
#define SWIFTDB_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SWIFTDB_ABI_VERSION 1

uint32_t swiftdb_abi_version(void);

/*
 * Return an allocated JSON response:
 *   {"ok":true,"result":{"handle":1}}
 * Release every non-null response with swiftdb_string_free.
 * The path must be a NUL-terminated UTF-8 string.
 */
char *swiftdb_open(const char *path);

/*
 * Execute a JSON request using the returned numeric handle.
 * The command/result schema is documented in docs/INTEROP.md.
 */
char *swiftdb_call(uint64_t handle, const char *request_json);

/* Release one open reference. Repeated opens of the same path share a handle. */
char *swiftdb_close(uint64_t handle);

/* Free a response allocated by this library. Never use free()/delete on it. */
void swiftdb_string_free(char *value);

#ifdef __cplusplus
}
#endif

#endif

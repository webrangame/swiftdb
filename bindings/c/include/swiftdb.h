#ifndef SWIFTDB_H
#define SWIFTDB_H

#include <stddef.h>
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
 * Open or create an authenticated, encrypted database.
 * The key must point to exactly SWIFTDB_ENCRYPTION_KEY_SIZE bytes.
 * The caller is responsible for key storage and must not persist it in the
 * database or source code.
 */
#define SWIFTDB_ENCRYPTION_KEY_SIZE 32u
char *swiftdb_open_encrypted(const char *path, const uint8_t *key, size_t key_len);

/*
 * Copy a plaintext database to a new encrypted file. The destination must not
 * exist; the source is opened read-only and left unchanged.
 */
char *swiftdb_migrate_to_encrypted(
    const char *source,
    const char *destination,
    const uint8_t *key,
    size_t key_len);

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

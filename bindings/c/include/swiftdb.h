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

/* Verify and copy an encrypted database to a new backup file. */
char *swiftdb_backup_encrypted(
    const char *source,
    const char *backup,
    const uint8_t *key,
    size_t key_len);

/* Verify and restore an encrypted backup to a new destination. */
char *swiftdb_restore_encrypted(
    const char *backup,
    const char *destination,
    const uint8_t *key,
    size_t key_len);

/* Re-encrypt an offline database under a new 32-byte key. */
char *swiftdb_rotate_encryption(
    const char *source,
    const char *destination,
    const uint8_t *old_key,
    size_t old_key_len,
    const uint8_t *new_key,
    size_t new_key_len);

/* Rebuild an offline encrypted database to remove superseded log frames. */
char *swiftdb_compact_encrypted(
    const char *path,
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

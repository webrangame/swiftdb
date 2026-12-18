# Compatibility policy

Before a stable 1.0 release, format and API compatibility claims require a
reviewed migration/fixture matrix.

## On-disk formats

- v1 plaintext log: readable and recoverable.
- v2 legacy encryption: readable and writable; sequence deletion/reordering
  detection is not guaranteed.
- v3 encrypted log: sequence-authenticated and readable/writable.
- v4 plaintext copy-on-write B+Tree: readable/writable after offline
  `Database::compact`; its integrity checks are not authentication.

Format version upgrades must add fixtures for old readers, new readers, crash
tails, corrupt pages, and migration failures.

## Public APIs

- Rust APIs follow semantic versioning after 1.0.
- The C ABI exposes a numeric ABI version and stable JSON request/response
  envelopes.
- The Node package follows npm semantic versioning and target-specific binary
  provenance.

Breaking pre-1.0 changes must be documented in the changelog.

# Contributing

SwiftDB is an experimental Rust document database. Correctness, recovery, and
clear failure behavior take priority over performance claims.

## Before opening a pull request

1. Check existing issues and roadmap; discuss format or API changes before
   investing in a large implementation.
2. Keep changes focused and include tests for new behavior.
3. Update related user and format documentation.
4. Run:

   ```sh
   cargo fmt --all -- --check
   cargo clippy --locked --workspace --all-targets -- -D warnings
   cargo test --locked --workspace
   cargo doc --locked --workspace --no-deps
   ```

5. Never add credentials, personal information, or real user database files.

## Storage and compatibility changes

The on-disk format is persistent user data. Do not silently change its meaning.
Format proposals must document versioning, migration, crash behavior, and
recovery tests. Do not claim encryption or power-loss guarantees that have not
been implemented and tested on the relevant platform.

## Pull requests and review

Describe the problem, design, tests, and known limitations. Maintainers may
request changes or defer features that need a design discussion. Public releases
require review of persistence and security implications.

By submitting a contribution, you agree that it may be distributed under this
project's MIT OR Apache-2.0 license.

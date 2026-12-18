# External audit request

SwiftDB requires a qualified independent reviewer to assess its cryptographic
and storage implementation before a stable production release.

## Engagement

The reviewer should:

- be independent of SwiftDB maintainers and implementation contributors;
- state which source revision and release candidate were reviewed;
- provide a scope, methodology, severity rubric, and dated report;
- return reproducible findings and verify remediations after fixes.

## Required evidence

- Source revision and signed/hashed release provenance.
- `cargo test --workspace --all-targets`.
- Strict Clippy and formatting results.
- Linux, macOS, and Windows CI runs.
- Crash and corruption test output.
- Format and migration fixtures.
- C and Node ABI integration test output.

Use [the audit scope](/docs/SECURITY_AUDIT_SCOPE.md) as the minimum scope.
The reviewer may expand it. Publication or acceptance of the external report
is a release blocker.

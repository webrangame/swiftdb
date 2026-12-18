# GitHub repository setup

SwiftDB is not published yet. Create an empty public `swiftdb` repository
without generating a README, license, or gitignore, then follow these steps:

1. Push the local `main` branch using the GitHub URL for the owner's account.
2. Confirm `README.md`, `LICENSE-MIT`, and `LICENSE-APACHE` render correctly.
3. In repository settings, enable branch protection for `main`; require all
   three OS matrix checks from the `Rust CI` workflow, disallow force pushes,
   and require review for changes to persistent format and cryptography.
4. Enable private vulnerability reporting and secret scanning where available.
   Never accept secrets, user database files, or credentials in issues.
5. Add actual maintainers to `.github/CODEOWNERS` and configure code-owner
   review after their GitHub usernames are known.
6. Publish releases only after validation appropriate to the release. Do not
   market encryption, platform durability, or performance claims that are not
   implemented and verified.

Third-party GitHub Actions in CI are pinned to a full commit SHA. Review and
update those pins deliberately when updating actions.

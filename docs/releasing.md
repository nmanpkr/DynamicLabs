# Releasing

GitHub builds both downloads. Nothing becomes public until someone publishes the draft.

1. Set the new version in `Cargo.toml` and `Cargo.lock`.
2. Copy [release-notes-template.md](release-notes-template.md) to `docs/release-notes/<version>.md`,
   replace `{{VERSION}}`, fill in the changes and delete the comment at the top. Keep the Discord link.
3. Push to `main`. When that commit passes the tests on Windows and Linux, the `draft-release` job in
   [ci.yml](../.github/workflows/ci.yml) creates a draft release with the Windows zip, the Linux
   archive and their `.sha256` files.
4. Check the draft on the [releases page](https://github.com/nmanpkr/DynamicLabs/releases), then publish
   it. Publishing creates the `v<version>` tag on the tested commit.

Pushing again before publishing replaces the draft, so edit the notes in the file, not on GitHub.
Without a notes file, or once the version's tag exists, the job does nothing.

`package.bat` and `package.sh` still build the same downloads on your own computer.

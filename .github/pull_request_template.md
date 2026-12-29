## What changed

What changes for someone using witchat, in a sentence or two.

## Follows

The official behavior this matches: an iOS/macOS file, type or constant, or an upstream pull request (`permissionlesstech/bitchat#N`). Link the proposal issue too.

- [ ] Adds no packet type, TLV, message format or Nostr kind of its own
- [ ] One concern; no unused public API
- [ ] No code from `bitchat-android` or another copyleft source
- [ ] No new dependency, or the proposal issue agreed to it and the license check accepts it

## Checks

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`, with tests for this change
- [ ] `cargo audit`, if `Cargo.toml` or `Cargo.lock` changed

## Phone

Say whether a phone was involved, and which cases from CONTRIBUTING.md you ran on which OS. Leave out Bluetooth addresses, identity fingerprints, peer ids, nicknames, and log lines that contain them. Name the board and the symptom.

Security reports do not go here. See SECURITY.md.

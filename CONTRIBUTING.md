# Contributing

Witchat 🧙‍♀️ is a desktop peer on the bitchat mesh. Working with the official phones comes first, new features second. For anything bigger than a fix, open a **Change proposal** issue before writing code.

## Most wanted

Tests anyone with two phones can run, no code needed. Each is open because no lab has shown it yet. The cases are under [Testing with phones](#testing-with-phones); report as in [Reporting results](#reporting-results).

- **A hop through the PC with Android** (P8): two phones that cannot hear each other, the PC in range of both.
- **A hop through a Linux PC** (P8 with the [Linux lab](#linux-lab)).
- **Vouch:** a phone sending its vouches to witchat. Witchat sends its own, but no phone has sent one back yet.
- **Groups:** removing someone from a group, and group messages over Nostr between people out of Bluetooth range.

## Scope

Witchat is downstream of the official bitchat apps. It does what the official iOS/macOS app does, on the same wire, so a phone cannot tell it apart from another phone. A change is in scope when:

- it matches a behavior of the official iOS/macOS app, or an upstream pull request (`permissionlesstech/bitchat#N`), and the description links the file, type or constant it follows;
- it adds no packet type, TLV, message format, Nostr kind or relay of its own;
- it does one thing. A fix and a refactor are two pull requests;
- it leaves no unused public API and no dead code "for later".

These are declined, however well written:

- Features the official apps do not have. Propose them upstream at [permissionlesstech/bitchat](https://github.com/permissionlesstech/bitchat); witchat follows once iOS ships them.
- Protocol extensions or "compatible" variants of the wire format.
- Code taken from `bitchat-android` (GPL-3.0), or from any other copyleft source.
- New dependencies that nobody asked for. Ask in the issue first, and name the crate and its license.
- Large rewrites, renames or formatting sweeps with no change in behavior.

Security problems: not in the issue tracker. See [SECURITY.md](SECURITY.md).

## Build and check

Rust 1.90+. Windows also needs the [MSVC Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (Desktop development with C++). Linux needs BlueZ and `sudo apt-get install -y libdbus-1-dev pkg-config libssl-dev libasound2-dev`.

```
cargo run -p witchat-app --features debug-overlay         # the app, with the timing overlay
cargo test --workspace                                    # all tests
cargo fmt --all                                           # formatting
cargo clippy --workspace --all-targets -- -D warnings     # lints, zero warnings
cargo audit                                               # known advisories (cargo install cargo-audit)
```

A release build (`cargo build -p witchat-app --release`, and the scripts and CI that do the same) leaves that feature off, so a download does not draw the timing overlay.

CI runs the same on Windows and Linux; Bluetooth code differs per OS, so a PR is ready when both are green. If PowerShell cannot find `cargo`, run `. .\scripts\use-rust.ps1`.

### Before you open a pull request

- [ ] `cargo fmt --all --check` prints nothing.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes. The workspace denies `todo!`, `unimplemented!`, `dbg!`, printing outside the command-line entry points, and `unwrap`/`expect` in `witchat-protocol`.
- [ ] `cargo test --workspace` passes, with new tests for the change.
- [ ] `cargo audit` exits 0 if you touched `Cargo.toml` or `Cargo.lock`.
- [ ] After adding a crate: `cargo run -p witchat-xtask -- dist <binary> <dir>` accepts every license.
- [ ] The code follows the rules below, including the ones no tool checks.

## Layout

| Crate | Owns |
|---|---|
| `witchat-protocol` | Wire format: packets, TLVs, fragments, capabilities. No I/O |
| `witchat-crypto` | Identity, Noise XX, signatures |
| `witchat-core` | Mesh router, peers, private chat, files, relay policy, gossip sync, notices, ping/trace. No radio, no clock thread |
| `witchat-ble` | Bluetooth LE central, and the GATT server on Windows (WinRT) and Linux (BlueZ) |
| `witchat-nostr` | Gift wraps, location channels and notes, relay directory, mesh gateway and bridge, Tor transport |
| `witchat-app` | Worker thread, iced GUI, settings, outbox, notifications, tray, headless relay |
| `xtask` | `dist`: checksums, provenance, third-party notices, license gate |

## Rules

- **The official iOS/macOS source (Unlicense) is the wire reference.** When you match a behavior, name the iOS type or constant in a comment or test, so it can be re-checked when upstream changes.
- **No code from `bitchat-android`.** It is GPL-3.0.
- **Permissive dependencies only** (MIT, BSD, Apache-2.0, ISC, Zlib and the like). `cargo run -p witchat-xtask -- dist <binary> <dir>` refuses to package anything else; run it after adding a crate.
- **Privacy fails closed.** No keys, tokens or private message text in logs. With Tor on, nothing connects directly. Notifications never show message text. Unsent private messages touch disk only sealed.
- **Windows and Linux ship together** for everything outside the radio and OS integrations.
- **Tests come with the change.** Protocol and routing are tested with two or three in-memory routers; `crates/witchat-core/src/private_chat/tests.rs` shows the pattern.
- **Claims need proof.** If no phone has shown it, the docs do not say it.
- **No identifiers in a pull request.** Leave out Bluetooth addresses, identity fingerprints, peer ids, nicknames, and log lines that contain them. Name the board and the symptom.
- Files stay under ~500 lines and functions short. Comments explain constraints the code cannot show.
- **No leftovers.** No `TODO`, `FIXME` or `HACK` comments outside tests. No real machine paths (`C:\Users\…`, `/home/…`), Bluetooth addresses or device UUIDs: use placeholders such as `AA:BB:CC:DD:EE:FF`. No keys, `nsec1…` strings or tokens, even fake-looking ones. No comments or commit trailers that name the tools you used.
- **No unsafe shortcuts.** No TLS verification switched off, `static mut`, `mem::transmute` or `from_utf8_unchecked`.
- **Logs stay private.** Never log key material, passwords, or the text of a private message. Lengths and `#mesh` previews are fine.

## Testing with phones

The mesh can only be proven against official bitchat. Install it from the App Store or Play Store (never from this repo). Write down each phone's model, OS version and bitchat version, and the `build:` line of witchat's diagnostics report.

Run each case from a fresh start of witchat, with the phone's screen on and bitchat open unless the case says otherwise. "Listed" means the sidebar under PEOPLE.

| Case | Steps | Pass when |
|---|---|---|
| P1 Discovery | Phone within 2 m, bitchat open. Start witchat | Phone listed within 30 s; witchat appears on the phone |
| P2 Public chat | Send a `#mesh` line from each side | Each arrives on the other side within 5 s |
| P3 Private chat | Click the phone's name, send a message each way | Both arrive; witchat shows delivered, then read |
| P4 Outbox | Turn the phone's Bluetooth off. Send it a private message from witchat. Turn Bluetooth back on within 10 min | The message arrives without resending by hand |
| P5 Files | Send a photo each way in the private chat | Opens on both sides at full size |
| P6 Walk away | Carry the phone out of range for 2 min, then back | Listed again within 30 s, no restart |
| P7 Background | After P1, put bitchat in the background on the phone for 5 min, then send from witchat | The message arrives; the phone stays listed |
| P8 Hop | Two phones that cannot hear each other (different rooms), the PC in range of both. Send `#mesh` from phone A | Phone B receives it; the diagnostics report shows relayed packets |

## Linux lab

A Pi 5 lab on 15 Dec 2026 passed L1 to L6 with an iPhone and an Android phone, except that L6's dialog needed `zenity`, which Pi OS lacks. Witchat now shows that message in a small window of its own; the Pi has not re-run L6 since. The hop (P8) is still open: it needs a space where the two phones cannot hear each other but both reach the Linux machine, such as one phone outdoors. The cases:

| Case | Steps | Pass when |
|---|---|---|
| L1 Advertising | `./witchat` | Status line reads `advertising bitchat service via BlueZ…`, not `central-only: …` |
| L2 Phone connects in | P1 with the phone | Log shows `phone subscribed to our GATT server`; P2 passes |
| L3 Two phones in | Both phones connected in at once (they share one `in:bluez` link) | Each sees `#mesh` from the PC and from the other |
| L4 Private over the inbound link | P3 and P5 | Both pass |
| L5 Relay service | Set up `witchat --relay` as in [docs/LINUX.md](docs/LINUX.md#headless-relay) | `systemctl --user status witchat-relay` is active; `systemd-inhibit --list` shows witchat on mains power; `journalctl --user-unit witchat-relay` prints counts every 15 min |
| L6 One copy | Start the window app while the relay runs | It refuses and names the relay |

## Reporting results

Open an **Interop report** issue for each failing case: the case id, what happened instead, roughly when (UTC), phone models and versions, and the diagnostics report (**witchat/ → debug → copy diagnostics report**, or `witchat --diag`). The report leaves out messages, keys and names. For L cases add your distro and `bluetoothctl --version`. Passing runs are worth a comment too: they tell us which phones work.

## Pull requests

- Link the proposal issue and the iOS behavior or upstream pull request the change follows (see [Scope](#scope)).
- One topic per commit; the message says what changed for the user.
- The description says what you tested: which cases above, on which OS.
- UI changes include before and after screenshots.
- Contributions are released under the [MIT license](LICENSE).

## Credits

Pull requests are not merged on GitHub here. Each release is published as one fresh snapshot of the project, so a merge would be overwritten by the next one. An accepted change is carried into the project by hand instead, and the pull request is closed with a note once the release that carries it is public. That is why GitHub's contributor list can leave out people who helped. They are named here, and in the CHANGELOG section of the release their work shipped in. When your code ships, that release's commit also names you as a co-author, so it shows on your GitHub profile. Reports and ideas that change what witchat does are credited the same way.

| Who | What | Release |
|---|---|---|
| [jeremiah-k](https://github.com/jeremiah-k) | Found that long messages never reached iPhones. The compression, fragment and prekey fixes build on [#9](https://github.com/BarefootJoey/witchat/pull/9); a stricter gift-wrap tamper test came from [#8](https://github.com/BarefootJoey/witchat/pull/8). Reported the file progress ([#11](https://github.com/BarefootJoey/witchat/issues/11)) and Bluetooth frame ([#14](https://github.com/BarefootJoey/witchat/issues/14)) bugs, and [#12](https://github.com/BarefootJoey/witchat/issues/12), [#13](https://github.com/BarefootJoey/witchat/issues/13) and [#15](https://github.com/BarefootJoey/witchat/issues/15); his reproductions are now tests | 0.2.0 |
| [dustytext-bot](https://github.com/dustytext-bot) | Asked for relays to keep and sync mesh notices ([#4](https://github.com/BarefootJoey/witchat/issues/4)) and to keep `#mesh` lines for 6 hours ([#3](https://github.com/BarefootJoey/witchat/pull/3)) before witchat had either; both arrived when witchat followed iOS's boards and 6-hour sync. Its Raspberry Pi reports ([#2](https://github.com/BarefootJoey/witchat/issues/2)) led to the clock note for headless relays | 0.2.0 |
| [bunbun-midi](https://github.com/bunbun-midi) | Asked for copyable chat text and color settings ([#7](https://github.com/BarefootJoey/witchat/pull/7)), which led to right-click Copy and the appearance settings | 0.2.0 |

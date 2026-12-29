<p align="center"><img src="assets/witchat-256.png" width="112" alt="witchat logo"></p>

<h1 align="center">witchat</h1>

<p align="center"><sub>\ˈwit-ˌchat\</sub></p>

<p align="center"><sub>an unofficial bitchat app for windows and linux</sub></p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/BarefootJoey/witchat?color=8a2be2" alt="Latest release"></a>
  <a href="../../actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/BarefootJoey/witchat/ci.yml?label=CI" alt="CI"></a>
  <a href="https://github.com/permissionlesstech/bitchat/releases"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FBarefootJoey%2Fwitchat%2FHEAD%2FCargo.toml&query=%24.workspace.metadata.bitchat&label=follows%20bitchat&color=orange" alt="Follows official bitchat"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-informational" alt="Windows | Linux">
  <img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FBarefootJoey%2Fwitchat%2FHEAD%2FCargo.toml&query=%24.workspace.package%5B%27rust-version%27%5D&label=rust&prefix=%E2%89%A5&logo=rust" alt="Minimum Rust version">
  <a href="LICENSE"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FBarefootJoey%2Fwitchat%2FHEAD%2FCargo.toml&query=%24.workspace.package.license&label=license&color=blue" alt="License"></a>
  <a href="../../releases"><img src="https://img.shields.io/github/downloads/BarefootJoey/witchat/total?color=success" alt="Downloads"></a>
  <a href="../../stargazers"><img src="https://img.shields.io/github/stars/BarefootJoey/witchat?style=flat&color=yellow" alt="Stars"></a>
</p>

<p align="center"><b>Your computer joins the same nearby chat the phones are already in.</b><br>
No account, no phone number, no install, and no server you sign up for. Independent of the official apps.</p>

<p align="center"><img src="docs/witchat_hero2.png" width="820" alt="witchat on a desktop monitor, mesh chat open"></p>

<table align="center">
  <tr>
    <td align="center" width="250">
      <a href="docs/witchat_screenshot1.png"><img src="docs/witchat_screenshot1.png" width="240" alt="A location channel, with people nearby and mesh peers in the sidebar"></a><br>
      <sub>Location channel</sub>
    </td>
    <td align="center" width="250">
      <a href="docs/witchat_screenshot2.png"><img src="docs/witchat_screenshot2.png" width="240" alt="A private chat with delivered and read receipts"></a><br>
      <sub>Private chat</sub>
    </td>
    <td align="center" width="250">
      <a href="docs/witchat_screenshot3.png"><img src="docs/witchat_screenshot3.png" width="240" alt="The info panel: features, message symbols, and privacy"></a><br>
      <sub>Info</sub>
    </td>
  </tr>
</table>

## When the network goes down, the people next to you are still there

A storm takes out the towers. The power is out across town. One company has an outage, or someone orders the internet switched off. Every messenger on your phone shows the same spinning wheel, because each one needs a server somewhere else to carry your words.

The phone in your pocket can still reach the phones around it. [bitchat](https://github.com/permissionlesstech/bitchat) sends messages over Bluetooth, straight from device to device: no towers, no account, no phone number, no server. A message can hop through other people's phones to reach someone too far away for a direct link. It is a second network that sits quietly beside the internet and keeps working when the internet does not.

It has two paths, and neither one needs you to sign up for anything. **Bluetooth** needs nothing but the devices. When some internet is left anywhere, private messages can also travel over **[Nostr](https://github.com/nostr-protocol/nostr) relays**: many independent servers that anyone can run, none of which holds your account, carrying sealed messages they cannot read. Lose every relay and the Bluetooth chat keeps going. Lose the Bluetooth link and a conversation can still cross a city over whatever relays remain. One computer that still has a connection can even share it with the phones around it.

The weak spot of the Bluetooth path is reach: a nearby chat stretches only as far as the phones people happen to have open. Computers fill that gap, and most of them are already in place. Homes, offices, shops, libraries and schools have one plugged in all day with Bluetooth inside. **Witchat 🧙‍♀️ lets that Windows or Linux computer join the chat.** Sit at it and talk, or leave it running in the tray to pass messages along for the phones around it. Every computer left on stretches the chat a little further: across a building, a block, a campus. The official apps run on iPhone, Mac and [Android](https://github.com/permissionlesstech/bitchat-android); witchat follows them rather than leading them, with no wire changes of its own.

### Set it up before you need it

A backup network only helps if it is already there when the main one fails. Once the internet is gone, it is too late to start.

- **You cannot download it then.** App stores, GitHub and [this Releases page](../../releases/latest) all need the internet. Put bitchat on your phones and witchat on your computers now.
- **Keep a checked copy.** Witchat is a folder you unzip and run, with no installer, so the same copy runs from a USB stick on any Windows or Linux computer, even one that never goes online. Check its hash while you can still reach this page (the Release notes also link a [VirusTotal](https://www.virustotal.com/) scan), keep `SHA256SUMS.txt` beside it, and check again on each machine. Each computer makes its own keys the first time it runs; the stick carries the program, not your identity.
- **The network is only as big as the devices already running.** A computer you leave on today is the relay someone else depends on tomorrow.
- **Trust is set up in person.** Verify the people who matter by [fingerprint or QR code](#private-messages) while you are together, and favorite them. Later, when nothing else can vouch for a message, you will know it is really them.
- **Distance needs a head start.** Two people who have chatted over Bluetooth swap Nostr addresses, so their private messages can reach each other later over any relay left. That swap happens in a Bluetooth chat, before you are apart.
- **Practice once.** Open it next to a friend's phone and send a message, so the first time is not during an emergency.

It is not an unbreakable network. Bluetooth is short-range, two cities stay two nearby chats, and [Honest limits](#honest-limits) says what is not proven yet. But everyone who sets it up ahead of time, and every computer left on, makes conversations a little harder to cut off.

**You can help without writing code.** Try it next to a phone. Leave a computer running `witchat --relay` ([Windows](docs/WINDOWS.md#headless-relay), [Linux](docs/LINUX.md#headless-relay)). Report what breaks ([CONTRIBUTING.md](CONTRIBUTING.md)). Tell someone who already has bitchat.

## What it does

Click a line to open it.

<details>
<summary>📡 <b>A real mesh peer</b>: joins the phones over Bluetooth, relays for them, and syncs <code>#mesh</code></summary>

- Binary packet encode/decode (v1/v2), padding, zlib/deflate, announce TLVs, public messages.
- BLE central: scan the official service UUID, connect, exchange frames. When the adapter supports the peripheral role, witchat also advertises the bitchat service so phones can connect in (WinRT on Windows, [BlueZ](https://github.com/bluez/bluez) on Linux).
- Public chat, TTL relay, fragment split/reassembly sized to each link's MTU, packet dedup, and iOS-compatible gossip sync ([Golomb-coded set](https://en.wikipedia.org/wiki/Golomb_coding) filters) so neighbors fill each other's `#mesh` and peer list without resending what the other already has.
- **📌 notices** in `#mesh`, as the iOS notices sheet: pin a short signed notice (urgent if it matters now) for 1 h to 7 days. Notices hop phone to phone, even offline, reach people who arrive later through sync, survive a restart, and disappear on their own. Only the author can delete one. An urgent notice from someone else shows one line in `#mesh`. The **geo** tab (in `#mesh` once location is on, and in each location room) shows the place's notices together with the Nostr location notes left around it, and can leave a permanent note there.
- Reconnects: witchat announces as soon as a link comes up, so a phone walking back into range sees it within seconds.
- `/ping nick` measures the round trip to a mesh peer (`pong from bob: 42 ms · 3 hops`). `/trace nick` estimates the path from the neighbor lists phones put in their announces (`estimated path: you → amy → bob (2 hops)`). Both work as on iOS.
- **witchat/ → debug**, after Android's debug sheet: a live mesh map, Bluetooth links with RSSI and traffic (disconnect any), nearby devices (skip a reconnect backoff), peers with session state and capabilities, packet counters with drop reasons, gossip sync, Nostr relay health, and a verbose-logging switch.
</details>

<a id="private-messages"></a>

<details>
<summary>🔒 <b>Private messages and groups</b>: end-to-end encrypted, with receipts, an outbox, and couriers for people out of range</summary>

- [Noise](https://noiseprotocol.org/) XX: pick a person and type. Witchat handshakes automatically, queues the message until the session is secured, resends until the phone acknowledges it, and shows delivered (✓) and read (✓✓) receipts. Transport uses the official explicit-nonce framing. Messages over the official 255-byte limit go out as several, split on word boundaries.
- **Outbox:** a message that is not acknowledged is kept for up to 24 h (100 per person, 8 delivery rounds, as iOS) and sent again, under the same id, whenever that person's phone is back in range. The line says "queued" until then, or "with couriers" once a nearby peer is carrying a sealed copy. The outbox survives restarts, sealed with [DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) (Windows) or a [Secret Service](https://specifications.freedesktop.org/secret-service/latest/) key (Linux); with no keyring it lasts until you quit. A message sent to an out-of-range favorite over Nostr is kept the same way until they acknowledge it. Receivers drop duplicates by message id, and witchat remembers received ids for 25 h so a resend after a restart is not shown twice.
- **Couriers**, as on iOS: while a mesh message waits, or after every Nostr relay has refused one, witchat seals a copy to the person's key (a one-time prekey from their published bundle when it has one, so a later key leak cannot open it) and hands it to up to three nearby mutual favorites or verified peers, who deliver it if they meet that person first. A relay that already accepted the message does not get a courier copy. Witchat carries mail the same way for others (opaque, 24 h, at most 40 envelopes) and opens mail carried to you. Couriers never see who wrote it or what it says. Details and limits: [SECURITY.md](SECURITY.md).
- Favorites and verification: star someone (sends the official `[FAVORITED]` notice; a moon means they favorited you first), compare fingerprints, mark them verified. People you verified vouch for the people they verified, as on iOS, and those show a dimmed ✓. After each handshake both sides exchange signed-key state, and witchat warns if it contradicts the announce.
- QR verification, compatible with iOS: settings shows a signed "scan to verify me" code that renews every 4 minutes. To verify a phone, hold its QR up to the webcam, open a screenshot of it, or paste the `bitchat://verify?…` link. Witchat marks it verified only when the phone proves it holds the key in the code. `witchat.exe --qr-lab` runs the swapped-key experiment.
- Over Nostr: inside a secure Bluetooth chat, each side sends its `npub` signed over its mesh keys, once both have written or the other is favorited or verified (bitchat 2.x route exchange). Favorites also send it with `[FAVORITED]`. When that person is out of Bluetooth range, witchat sends an iOS-compatible gift wrap ([NIP-17](https://github.com/nostr-protocol/nips/blob/master/17.md), [NIP-59](https://github.com/nostr-protocol/nips/blob/master/59.md): kinds 1059/13/14, XChaCha20-Poly1305) through the iOS relays, with receipts. Offline favorites stay in the sidebar.
- **Private groups**, as iOS: `/group create <name>`, then `/group invite <nick>` for people you have a secured private chat with (`name#abcd` from the people list tells two people with the same name apart, and the notice shows the fingerprint you invited). `/group remove <nick>` changes the group key so they cannot read on; `/group leave` and `/group list` do what they say. Messages are sealed to the group, carried by every node, and go over Nostr relays to members out of Bluetooth range. Needs an OS keystore (always on Windows; on Linux, a running keyring). Tried with an iPhone: a group made on either side reaches the other. Removing someone and group messages over Nostr are not tried yet.
- Private message and group history is never written to disk (only the encrypted outboxes of unsent messages are).
</details>

<details>
<summary>📍 <b>Location channels</b>: rooms for your block, neighborhood, city or region, over Nostr</summary>

- **#location channels…** opens the iOS-style list: after you click **get location and my geohashes** once, it shows your block, neighborhood, city, province and region cells with `[N people]`. The position (Windows location, or [GeoClue](https://gitlab.freedesktop.org/geoclue/geoclue) on Linux) is used only as [geohashes](https://en.wikipedia.org/wiki/Geohash), kept in memory, never stored; once you have allowed it, witchat takes a fresh fix at each launch so phones keep counting you. **remove location access** turns it off.
- With a channel open, **HERE IN #cell** lists who was heard in the last 5 minutes. Click a name to message them privately; the message is gift-wrapped between your key for that cell and theirs, so it is not linked to your mesh identity. A phone round trip for these messages is not in the lab log yet.
- **quick join** suggests your region's channel, bookmarks (⚐/⚑) are kept, **teleport** joins any geohash (`/geo 9q8yy` works too). Posts to a cell you are not in carry the `teleport` tag, as on iOS.
- Each channel uses the 5 relays closest to the cell from the same directory iOS uses, refreshed daily from bitchat's GitHub list and validated by the iOS rules.
</details>

<details>
<summary>📎 <b>Files, voice and payments</b>: photos, voice notes and PDFs, encrypted in private chats; nothing auto-plays</summary>

- Incoming images, voice notes and PDFs (signed broadcast, or encrypted in a private chat) are validated (MIME allow-list, magic bytes, 1 MiB cap), saved to `Downloads\witchat` and shown inline. Voice notes play inside witchat. **Nothing auto-plays.**
- The 🎤 button records a voice note (up to 2 min), at the phones' settings. In `#mesh`, or a private chat with someone in Bluetooth range, it streams live while you talk, like push-to-talk on a phone. Send files with **+**, drag-and-drop, or `/send <path>`; photos are shrunk to about 45 KB, as phones do. Witchat advertises the iOS private-media capabilities, so phones send encrypted, and missed private files are resent when the phone reconnects.
- Live push-to-talk from a phone shows "talking live"; the finished note arrives as usual. Witchat does not play live audio yet. Settings > **live voice messages** (on by default, as iOS) turns live streaming off both ways: the 🎤 records a whole note, and live bursts from phones are ignored.
- `/pay <cashu-token>` sends a [Cashu](https://cashu.space/) token as iOS does (public chats need `/pay <token> public`). Cashu tokens and Lightning invoices become chips that open your wallet. Witchat is a carrier, not a wallet.
</details>

<details>
<summary>🖥️ <b>A desktop app that stays out of the way</b>: the tray, a headless relay, quiet notifications, and command help</summary>

- **Keeps running in the tray:** closing the window leaves witchat relaying and receiving; the tray icon reopens it, mutes notifications, or quits. Settings > NOTIFICATIONS turns this off. Linux needs a notification-area host (GNOME/KDE panel). **Start at login** (off by default) starts it hidden in the tray. **Stay awake while relaying** (off by default) holds off idle sleep on mains power.
- **Share internet with the mesh** (settings, off by default): phones nearby with no connection of their own post and read location channels through this PC. It carries only public location chat the phone has already signed, and cannot change it. The same switch bridges `#mesh` with other Bluetooth groups in your neighborhood: your `#mesh` lines also go to that neighborhood's relays under a separate identity for the area, and lines from the other groups show marked `↔`. `/nearby` keeps your lines in radio range. A relay node turns it on with `--relay --gateway`.
- **Headless relay:** `witchat --relay` runs a separate relay node with no window, for a PC or Linux box left on ([Linux](docs/LINUX.md#headless-relay), [Windows](docs/WINDOWS.md#headless-relay)). **witchat/ → debug → what this PC does for the mesh** shows what any instance relays, as counts only.
- **Notifications:** a toast for private messages and @mentions while witchat is in the background; clicking it opens the chat, and the taskbar flashes for the same messages unless notifications are muted. Toasts name who wrote and where, never the message, because they can show on the lock screen. The panic wipe clears them from the notification history.
- **Appearance:** settings > APPEARANCE picks the theme (dark by default, light, or system to follow the computer) and the style: the matrix stream, or bubbles with your messages on the right.
- BitChat-style UI: `witchat/ @nick` header with inline nickname editor, IRC-style `<@nick> text [HH:MM:SS]` rows with per-peer colors, unread envelope, "seen recently" peers, `#geohash` tags and links you can click. Right-click a message to copy it.
- **Right-click menus in the sidebar**, as in the iOS chats list: a person to message, show fingerprints, pin, mark unread, mute or block; a group to open, pin, mark unread, mute or leave; a location channel to copy an invite, bookmark it or leave. Pinned chats lead their section. A muted chat still receives, with no toast or taskbar flash.
- **Contact card:** the **contact** button on a private chat opens their details beside it: how they can be reached, their Nostr key, fingerprints with mark verified, a mute switch, and your own name for them, which stays on this PC.
- **Command help while you type:** `/` shows matching commands; Up/Down picks, Tab or Enter completes. After the command word, its usage stays above the composer and the next word completes too: `/group` subcommands, people nearby for `/msg` or `/block`, people not yet in the open group for `/group invite`. `@` completes names. Settings and info open from the `witchat/` title.
</details>

<details>
<summary>🛡️ <b>Safety and privacy</b>: verification, blocking, opt-in Tor, and a triple-click panic wipe</summary>

- QR and fingerprint verification (see private messages above), and a warning when a peer's signed keys contradict its announce.
- `/block` hides a person and keeps their files off disk. `/clear` empties a chat.
- **Panic wipe:** triple-click the title (or **panic wipe** in settings) to wipe identity, favorites, bookmarks, history, the outbox, mail you are carrying, and the list of peers this PC has met, after one confirmation.
- **Opt-in Tor**, fail-closed: with **route relays through tor** on, every relay connection goes through a [Tor](https://www.torproject.org/) already running on this PC, and witchat sends presence like the phones. Otherwise relays see your IP address, and the location sheet says so.
- Optional saved history: `/history on` keeps `#mesh` and location lines as plaintext JSON (newest 2,000 per channel). Off by default; `/history off` and the panic wipe delete it.
</details>

## 📥 Download

Get `witchat-<version>-windows-x86_64.zip` or `witchat-<version>-linux-x86_64.tar.gz` from [Releases](../../releases). Unzip the folder and run the program inside it. There is no setup program: nothing is written to Program Files, and there is no uninstall entry. Put the folder in Downloads, on the desktop, or on a USB stick. Delete the folder when you want the program gone.

Witchat never checks for updates by itself, so it makes no call home. To see whether yours is current, compare the version in **witchat/ → info → about** with the [latest release](../../releases/latest), which that card also links to. Your keys, favorites, and settings stay with your user account, so a newer zip does not reset them and a copy of the folder does not carry them to another computer. On Windows that is `%APPDATA%\witchat`. On Linux it is `~/.local/share/witchat`. Logs sit beside that data. **Panic wipe** clears it. **Start at login** is off until you turn it on; that setting is what adds a startup entry. More on the keys: [Honest limits](#honest-limits).

Each archive carries a `.sha256`, a provenance `.json` (git commit, compiler, build time) and `THIRD-PARTY-NOTICES.txt`. Witchat is [MIT licensed](LICENSE). What changed and what is known not to work yet: [CHANGELOG.md](CHANGELOG.md).

<a id="first-run-the-warnings"></a>

### ⚠️ First run: the warnings

The Windows exe is unsigned, so Windows will warn you before witchat opens. The browser, SmartScreen, and sometimes Defender all say the file is unknown. Those warnings are expected. They are not a report that this file is a known virus. Do not turn Defender off, and do not turn off ransomware protection.

Trust the file when its hash matches this Release, and only then. A match means you have the file the project published. It does not mean Microsoft has reviewed witchat. If the hash differs, delete the download and get it again from the Release page. Do not run a copy that arrived by mail or from another site. Copying the folder to a USB stick can hide the SmartScreen window and still proves nothing; check the hash anyway.

1. The browser may say the zip is uncommon or block it. Keep it only when the download came from this project's Release.
2. Check the zip before you unzip it. In PowerShell, `Get-FileHash .\witchat-<version>-windows-x86_64.zip` matches the Windows line in `SHA256SUMS.txt` on that Release page. Capital letters do not matter.
3. Unzip. In that folder, `Get-FileHash .\witchat.exe` must match `witchat.exe.sha256` sitting next to the program. That file is the hash of the exe. `SHA256SUMS.txt` is the hash of the zip, so the two numbers are different on purpose.
4. In File Explorer, double-click `witchat.exe`. A window may say the publisher could not be verified. After the hash matched, choose **Run**.
5. A blue window titled "Windows protected your PC" is SmartScreen. The publisher line says unknown. Click **More info**, confirm the name is `witchat.exe`, then **Run anyway**. Windows remembers that file, so the next start is quiet.
6. A toast that says "Risky action blocked", or a window that says "Access is denied", usually means the folder is on the Desktop or inside OneDrive. Defender's ransomware rule is blocking an unsigned program from writing there. Open **Windows Security → Protection history**, select that event, and choose **Allow on device**. Then start `witchat.exe` again from File Explorer. If it still will not start, the remaining clicks are in [docs/WINDOWS.md](docs/WINDOWS.md#defender-risky-action-blocked--access-is-denied).

- **Linux:** needs BlueZ. There is no publisher dialog. `tar -xzf witchat-*.tar.gz && sha256sum -c witchat.sha256` prints OK, then `./witchat`. Notes: [docs/LINUX.md](docs/LINUX.md).

## Quick start

1. Open official bitchat on a phone near the PC, Bluetooth on. Keep it open on the screen until the PC finds it: a PC cannot discover an iPhone while bitchat is in the background.
2. Start witchat with Bluetooth on. The phone shows up in the sidebar within seconds; type in `#mesh`.
3. Click a person to message them privately. Once you have both written, your apps swap Nostr addresses, so the chat keeps going over relays when you are apart. Star them, and have them star you, to keep them in your sidebar while they are away.

Bluetooth off (`HRESULT 0x800710DF`) and other radio trouble: [docs/WINDOWS.md](docs/WINDOWS.md) or [docs/LINUX.md](docs/LINUX.md). Logs rotate under `%LOCALAPPDATA%\witchat\witchat\data\logs` (Windows) or `~/.local/share/witchat/logs` (Linux). Filing a bug? Attach the report from **witchat/ → debug → copy diagnostics report** (or `witchat --diag`); it leaves out messages, keys and names.

## Honest limits

- **Relaying through a PC is lightly tested.** Official phones are central and peripheral; witchat is always central and also advertises when the adapter supports it, on Windows and on Linux through BlueZ. Relaying between two phones through the PC has been shown once in a lab (an iPhone and an iPad out of each other's range, 2-hop ping), not yet with Android. On a Raspberry Pi 5 an iPhone and an Android phone connected in at once, `#mesh` reached both, and private messages went both ways with the Android phone. A hop through a Linux PC has not been shown yet. Phones that only see you over **Wi-Fi Aware** will not appear until they advertise Bluetooth.
- **Needs a phone.** The mesh cannot be proven without official bitchat nearby.
- **Runs while witchat runs.** Closing the window leaves it in the tray (Windows, and Linux when the desktop has a notification area). Quit from the tray icon, and it stops relaying.
- **Not a wallet.** `/pay` and payment chips are a carrier, like official bitchat.
- **Tor is opt-in and not bundled.** Settings > TOR routes relays through [Tor Browser](https://www.torproject.org/download/) (`127.0.0.1:9150`) or the tor service (`127.0.0.1:9050`). Without it, location channels and Nostr messages reach relays from this PC's IP ([Windows](docs/WINDOWS.md#tor-opt-in), [Linux](docs/LINUX.md#tor-opt-in)).
  The terminal clients use the desktop Tor setting. The headless relay has its own `relay/social.json`. If witchat cannot read the settings or the proxy address is invalid, it stops before connecting. Check the desktop profile with `witchat --diag` or the relay profile with `witchat --relay --diag`, then repair the file named at startup. Deleting it resets Tor to off.
- **Keys on disk.** On Windows, identity, the outbox, and the public keys of peers this PC has met are encrypted with DPAPI for your account. On Linux they are wrapped with a session keyring (Secret Service) key when one is available; with no keyring you can set a passphrase (`--passphrase`, [docs/LINUX.md](docs/LINUX.md#a-passphrase-when-there-is-no-keyring)); otherwise the identity is an owner-only file and the outbox and peer list stay in memory. Details: [SECURITY.md](SECURITY.md).
- **[iced](https://iced.rs/) GUI, not Win32/GTK,** and **not a Mac client** (official bitchat covers macOS).
- **Do not install official Android from this repo.** Use Play Store or their [reproducible releases](https://github.com/permissionlesstech/bitchat-android/releases).

## Build

Requires [Rust](https://rustup.rs/) 1.90+ and, on Windows, [MSVC Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (Desktop development with C++).

```
cargo test --workspace
cargo build -p witchat-app --release
```

Release binary: `target/release/witchat.exe` (Windows) or `target/release/witchat` (Linux). Packaging writes the same unzip-and-run folder as the Releases page: `powershell -File scripts/build-windows.ps1` or `bash scripts/build-linux.sh`. If PowerShell says `cargo` is not recognized, run `. .\scripts\use-rust.ps1` first.

Command-line flags:

```
cargo run -p witchat-app -- --scan            # terminal mesh client instead of the GUI
cargo run -p witchat-app -- --relay           # headless relay node, own identity (docs/LINUX.md, docs/WINDOWS.md)
cargo run -p witchat-app -- --relay --gateway # headless relay that also shares this PC's internet with the mesh
cargo run -p witchat-app -- --testnet         # official Debug phone builds (UUID …4B5A)
cargo run -p witchat-app -- --no-advertise    # connect out to phones only; do not publish the GATT service
cargo run -p witchat-app -- --low-power       # scan in windows as on battery, even when plugged in
cargo run -p witchat-app -- --diag            # print the redacted diagnostics report and exit
cargo run -p witchat-app -- --ble-links       # with witchat closed: does Windows still hold a phone's connection?
cargo run -p witchat-app -- --geohash 9q8yy   # terminal location-channel client
cargo run -p witchat-app -- --geo-lab dn      # why a phone does or doesn't list witchat in a cell
cargo run -p witchat-app -- --qr-lab mine     # swapped-key QR experiments
```

## Commands

| Input | Effect |
|---|---|
| text | send to the open conversation (`#mesh`, a private chat, or a location channel) |
| `/msg nick text` | private message from anywhere (handshakes automatically) |
| `/nick name` | change nickname and re-announce (default `anon` + 4 digits, as on the phones) |
| `/fav nick` / `/unfav nick` | favorite or unfavorite someone and tell them |
| `/hug nick` / `/slap nick` | iOS emotes |
| `/ping nick` / `/trace nick` | round-trip time / estimated mesh path to a mesh peer (`#mesh` and mesh private chats) |
| `/geo <cell>` / `/leave` | join a location channel / leave the open one |
| `/send <path>` | send an image (JPEG and PNG are shrunk to about 45 KB, as phones do), voice note or PDF (max 1 MiB) |
| `/sendvisible <path>` | private chat with a peer lacking encrypted media: send signed but readable |
| `/pay <token>` | send a Cashu token (`/pay <token> public` in public chats) |
| `/group create\|invite\|remove\|leave\|list` | private groups; invite, remove and leave act on the open group |
| `/block [nick]` / `/unblock [nick]` | hide or unhide someone |
| `/clear` | empty the open conversation |
| `/history [on\|off]` | saved `#mesh`/location history (off by default) |
| `/nearby` | with internet sharing on: keep your `#mesh` lines in radio range instead of bridging them, or bridge them again |
| `/who` | re-announce |
| `/help` | list commands |
| `/hs nick` | force a fresh Noise handshake (troubleshooting) |

## Security and contributing

How witchat protects you, what it does not protect, what it keeps on disk, and how to report a vulnerability: [SECURITY.md](SECURITY.md). Building, checks, project rules and phone test cases: [CONTRIBUTING.md](CONTRIBUTING.md). Everyone whose reports, ideas or code made it in is named in [Credits](CONTRIBUTING.md#credits).

## License

MIT. The protocol is reimplemented from the official iOS/macOS sources, which are released under the **Unlicense**. Official Android is **GPL-3.0**; it was used only as a read-only reference and never copied.

# Changelog

## 0.2.0 (2026-12-29)

Witchat now follows official bitchat 2.2.2: its wire format and security checks were compared with the 2.2.2 source, and it was tried with current iPhone and Android phones. Every change below matches what the iPhone app does, and none adds anything of its own to the wire.

**Highlights**

- **Private groups** that work with iPhones: make one on either side, invite people you have a secure chat with, and removing someone changes the key.
- **📌 Mesh notices:** pin a signed notice in `#mesh` that hops phone to phone, reaches people who arrive later, and survives a restart.
- **Share internet with the mesh:** one PC that is online gives nearby phones their location channels and links `#mesh` with other Bluetooth groups in the neighborhood.
- **More at home on the desktop:** contact cards, right-click menus with pin, mute and mark unread, light and dark themes, a bubble layout, and a round of security fixes that match the iPhone app's checks.

**New**

- **📌 Mesh notices.** Pin a short signed notice in `#mesh` for 1 hour to 7 days. Notices hop phone to phone, reach people who arrive later, and survive a restart. The **geo** tab shows a place's notices together with the Nostr location notes left around it.
- **Vouch.** People you verified tell witchat whom they verified, and those people show a dimmed ✓.
- **Share internet with the mesh** (settings, off by default). Phones nearby with no connection of their own use location channels through this PC, `#mesh` reaches other Bluetooth groups in your neighborhood (their lines are marked `↔`), and a message for someone out of reach is also left on the relays for a courier. `/nearby` keeps your lines in radio range. `witchat --relay --gateway` does the same with no window.
- **Live push-to-talk.** In `#mesh`, or a private chat with someone in Bluetooth range, the 🎤 streams while you talk. Settings > **live voice messages** turns live streaming off both ways. Witchat still does not play live audio from phones.
- **Voice notes on Linux.** The 🎤 records from the desktop's microphone (the ALSA default device, served by PipeWire or PulseAudio).
- **Appearance.** A light or dark theme, or follow the computer, and a bubble layout beside the matrix stream.
- **Copy a message** with a right-click. Panic wipe clears the clipboard.
- **Private groups**, as iOS: `/group create <name>`, then invite people you have a secured private chat with. Removing someone changes the group key, so they cannot read on. Messages are sealed to the group and reach members over Bluetooth, or over Nostr relays when they are out of range. Needs an OS keystore: always on Windows, and on Linux when a keyring is running.
- `#mesh` lines from the last 6 hours survive a restart and sync to neighbors that missed them.
- **How a private message would travel.** A private chat's header shows a blue dot for **bluetooth** or **mesh relay**, a purple one for **nostr**, or gray for **offline**, as iPhones do, and the people list shows the same dot. With Bluetooth off, a strip across the chat says so.
- **Up and Down in the message box** jump to the start or end of the line, as in a browser. With the slash-command list open they still pick a command.
- **@ name suggestions.** Type `@` and the first letters of a name: up to 4 people nearby (in a location channel, who posted there lately) are listed, as on iPhones. Tab, Enter or a click puts the name in; blocked people are never listed.
- **Command help while you type.** After a command, its usage stays above the box until you send, and the word you are typing completes: `/group` offers create, invite, remove, leave and list; `/group invite` offers people nearby who are not in the group, `/group remove` its members, and `/msg`, `/hug`, `/block` and the rest offer people nearby (a name with a space completes to the peer id). Tab, Enter or a click takes it.
- **Contact card.** The **contact** button on a private chat opens a details pane on the right, laid out in the same grouped cards iPhones now have: their initial, name and how they can be reached, their Nostr key to copy, both fingerprints (folded until you open them) with mark verified and a link to the QR scanner, and clear chat and block, each asking once before it acts. The chat stays in view; **✕** or Esc closes it.
- **Mute one person.** The contact card's **mute notifications** switch stops toasts for that person's private messages only; the people list marks them **muted**. Messages still arrive.
- **Local alias.** Give someone your own name for them on the contact card; witchat shows it instead of the nickname they chose, in the people list, the chat header and #mesh. It stays on this PC. Leave it blank to go back to their nickname.
- **Settings and info in cards.** Each section of settings and info sits in its own labelled card, as on iPhones, and every on/off setting is a switch.
- **Tidier header and sidebar.** A thin line under each header, the people count in a pill that keeps its width, and the favorite, contact and notices buttons as icons that say what they do when you point at them. Settings, debug and info are one segmented control, and the sidebar's section names match the cards.
- **Tray menu: status and mute.** Right-click the tray icon: the top line says how many phones are in Bluetooth range and whether the relays are online, refreshed each minute, and **Mute notifications** is the same switch as Settings > private messages and mentions, kept after a restart.
- **Right-click menus in the sidebar.** Right-click a person, a group or a location channel for its menu, as on iPhones: message, show fingerprints, block or unblock a person; open or leave a group; copy an invite to a location channel, bookmark it or leave it. Block and leave ask once first, and so does copying an invite to a small area, since it shows interest in that place.
- **Pin a chat.** Pin a person or a group from its menu: pinned rows lead their section, tagged **pinned**. Pins stay on this PC, sealed with your favorites and blocks, and a panic wipe clears them.
- **Mark as unread.** Mark a person or a group unread or read from its menu: it shows a dot, counts in the unread envelope and in "open unread", and clears when you open it. Like unread counts, the mark is not kept after a restart.
- **Mute a person or a group from the menu.** A muted group raises no notification and does not flash the taskbar; its lines still arrive and its row is tagged **muted**. A person's mute is the same switch as on the contact card.
- **Is this the latest version?** Info > About links to the releases page. Witchat itself never checks for updates, so it makes no network call to find out.

**Fixed**

- The taskbar button flashes only for what would show a notification (a private message, a mention, a group line or an urgent notice), not for every unread `#mesh` or location line, and not at all while **Mute notifications** is on.
- The **reset Bluetooth** offer goes away once a phone connects, which shows the radio works after all.
- Private messages over the internet work with iPhones on bitchat 2.x again. iPhones no longer have a favorite star; the two apps swap Nostr addresses inside a secure Bluetooth chat once both people have written, or one has favorited or verified the other. Witchat now does the same, so no favorite is needed.
- A private message to someone who was in Bluetooth range for a moment and left no longer waits for them to come back. If it is not answered within a few seconds, it also goes over the internet when witchat has their Nostr address, as iPhones do.
- A secure chat that starts before the other device has introduced itself no longer warns that its key "does not match its announce", and the Nostr address swap no longer waits for the next message because of it.
- Notices saved from an earlier run show as soon as witchat starts, not only once a new one arrives.
- Pinned notices are readable: each sits on a light card, not solid green that hid who wrote it.
- Scroll bars are a quiet thumb that brightens under the pointer, not a bright green bar.
- When Windows aborts the start of advertising, witchat tries again after 30 s, then on a growing delay up to 10 minutes, and the footer says a retry is coming. An advertisement that stops later, or Bluetooth turned off and on again, starts it again. Before, one bad start left the whole run central-only.
- Linux with no session keyring (a Pi relay): `--passphrase` locks the identity, outbox and the other keystore files with a passphrase instead of leaving the identity in plain text. A relay can read it from `--passphrase-file` or a systemd credential. Steps: [docs/LINUX.md](docs/LINUX.md#a-passphrase-when-there-is-no-keyring).
- Linux: when witchat started from the desktop cannot run, because the relay has Bluetooth or the keys are locked with a passphrase, it says why in a small window. Before, the reason needed `zenity`, which Pi OS does not ship, and went only to the log.
- A private message longer than about 4 KB is refused, and the composer keeps it with a note to send it as a file. Before, a long paste went out as hundreds of separate messages, most marked failed, and the rest were sent again over Nostr.
- A private file or a `#mesh` photo over about 120 KB failed to reach an iPhone from Windows: it went in pieces too big for one Bluetooth write. It now goes in pieces that fit, as iOS sends them. Android still drops any file over about 120 KB, as it does one from an iPhone.
- Photos are shrunk before sending, as iOS does: turned upright, at most 448 px on the long side, and saved as a JPEG of about 45 KB, without the original's metadata (such as GPS). Before, a photo went at full size, and one over about 120 KB never reached an Android phone. A JPEG or PNG up to 10 MB can now be picked; GIF and WebP still go as they are.
- Light mode: your own nickname, keys and the unread count are a darker orange that is readable on white and on the selected row.
- A secure chat no longer stalls when witchat's first step went out while the other phone was away: witchat now answers the phone's own first step, so a photo from an iPhone is not refused as "Encrypted media required".
- The orange "not delivered over BLE" notice clears once the message shows ✓.
- A line break pasted into the message box becomes a space, as on iPhones, instead of joining the words.
- Lines that arrive late, such as `#mesh` history from sync, take their place by time instead of showing at the bottom, as on iPhones.
- A photo or voice note an iPhone sends over the internet no longer vanishes. Witchat cannot download it yet, so the chat says what arrived and to open it on a phone.
- Long messages now reach iPhones. Witchat compressed them in a format iOS cannot read; it now sends raw DEFLATE as iOS does, and keeps a relayed message's bytes exactly as received.
- Files that compress very well, such as a text file of repeated lines, now reach iPhones on bitchat 2.1: past the limit it accepts for files, they go out uncompressed.
- Linux: a phone that connected to the PC, with no link the PC opened to it, now gets private chats. The PC's replies to it, from the first step of a secure session on, went out on no link.
- Messages from iPhones on bitchat 2.0.0 and 2.1.0 are accepted.
- Phones answer witchat's sync requests again: they are now signed, as iOS has required since July.
- A `#mesh` line shows only when its sender's signature verifies.
- A forged packet can no longer make an absent person look present, which sent private messages to the mesh instead of Nostr or a courier.
- Private chats: a session is replaced before it is a day old, a handshake whose key does not match the sender fails, one bad message no longer breaks a working session, and an unanswered message takes its last try on a fresh handshake.
- Location rooms no longer list people who left a while ago, and a room left open for days stops using more memory.
- Windows: no console window beside the app when it starts from Explorer or at login.
- A file a Bluetooth link dropped part of no longer shows as sent: its line says **partly sent** or **not sent**. A long message only partly sent says so too.
- A Bluetooth frame that can never be read no longer throws away the messages that arrived right after it.
- Windows: after a quick restart, a phone that stops answering right away now brings up the "reset Bluetooth" offer. Windows had already let go of the old connection, so witchat stayed quiet while the phone kept answering it.
- The panic wipe question shows at the top of the panel, `/hug` and `/slap` look as they do on iOS, a private chat keeps one name color, and a rename heard only through sync shows.

**Security**

- The desktop and terminal clients use the same Tor setting. The headless relay checks its own profile. An unreadable settings file or invalid proxy stops startup. Panic wipe keeps the Tor setting in place throughout the wipe.
- Public diagnostics use temporary numbers for devices and peers and leave out log lines, raw errors, local paths and relay addresses.
- Saved state uses fresh temporary files. On Linux, new state files, downloads and voice notes are owner-only. A recording cannot overwrite an existing file.
- Dependency fixes: `snow` 0.9.7 (a handshake rollback that could stall sessions, RUSTSEC-2026-0626), `serde_json` 1.0.157 (stack overflow on hostile input), and `nostr-sdk` 0.45.6 (an event reusing the id of one already checked skipped its signature check, so a hostile relay could show a forged location-channel message; private messages check their own signatures and were not exposed). Also `rustls-webpki`, `webpki-roots` and `url` patches.
- A favorite's Nostr key is now signed in the favorite notice and accepted only from its proven owner.
- Fragments are reassembled as iOS does: per sender, first copy wins, within one memory budget.
- Prekey bundles are relayed only after both signatures verify, and each is tied to the key that signed it.
- Someone in range can no longer make a person vanish from your list by sending a "leaving" notice in their name. Witchat now acts on it, and passes it on, only when it is signed with that person's own key, as iOS does. A genuine one also ends the secure chat with them, so private messages go by courier or Nostr instead of to a phone that has left.
- Witchat takes old messages marked as sync replies only from a nearby device it just asked, and only kinds sync is meant to carry, as iOS does. Before, anyone could send them unasked.
- Messages stamped more than 2 minutes away from this computer's clock are dropped, as iPhones already do; old messages replayed by sync still arrive. Keep the clock set automatically: a computer more than 2 minutes off cannot talk to iPhones.
- Blocking someone now also deletes their `#mesh` lines from what witchat passes on to nearby devices, forgets their Nostr address and clears the favorite both ways, as iPhones do. After an unblock, private messages over the internet resume once they share their address again.
- A message rebuilt from pieces is dropped when it is not the kind of message its pieces said they carried, as iOS does.
- Sealed group messages carried for other people are no longer saved to disk; they stay in memory, as on iOS. Any an earlier build saved are deleted on the next start.
- A shared file older than 15 minutes, or a private file falsely marked as a sync reply, is dropped and not passed on, as iOS does.
- Packets of a type witchat does not know are dropped instead of passed on, as iOS does, so the mesh cannot be used to spread arbitrary data through it.
- An announce whose signature or keys do not check out is now ignored and not passed on, as iOS does. Before, witchat kept it to show a name, so someone in range could plant keys that vouches, group invites, `#mesh` signature checks and relay drops then trusted.
- A peer id always names that peer. Before, someone could take another person's id, or a copy of their nickname, as their own nickname and receive that person's private messages over Nostr, live voice, files or a group invite. A nickname now counts only when one person nearby has it; otherwise use the `name#abcd` the people list shows, as on iOS, or their peer id. The group invite notice names the person matched, by the nickname they announce, not the text you typed, and shows the start of their fingerprint, so a wrong match is plain at once.
- A group at the very last key number can no longer be changed. Before, inviting or removing someone wrapped the number back to 0, so every member ignored the change while witchat said it worked.
- On Linux, a group or nickname chosen by someone else can no longer add links or formatting to a desktop notification.
- `witchat --scan` and `--geohash` replace control characters in what other people send, so a notice, line or group name cannot move the cursor, rewrite earlier lines or reach the clipboard in your terminal.

**Thanks**

Jeremiah K (jeremiah-k) found the compression bug. The compression, fragment and prekey changes above build on pull request #9, and a stricter gift-wrap tamper test comes from #8. He also reported the file progress (#11) and Bluetooth frame (#14) bugs fixed above, and three more (#12, #13, #15) that the fragment and presence fixes above already covered; his reproductions are now tests. dustytext-bot asked for relays to keep and sync mesh notices (#4) and to keep `#mesh` lines for 6 hours (#3) before witchat had either; both arrived when witchat followed iOS's boards and 6-hour sync. Its Raspberry Pi reports (#2) led to the clock note for headless relays. bunbun-midi asked for copyable text and color settings (#7), which led to Copy and the appearance settings. How credit works here: [CONTRIBUTING.md](CONTRIBUTING.md#credits).

**Known issues**

- Tried with an iPhone: a group made on either side reached the other, and mesh notices were posted both ways. Not tried yet: removing someone from a group, group messages over Nostr, deleting a notice from the other side, sharing internet with the mesh, live push-to-talk, and recording on Linux. Vouch: witchat sent its list to an iPhone, but no phone has sent one back yet.
- Linux: on a Raspberry Pi 5, an iPhone and an Android phone connected in at once, private messages and a photo came through, and the relay service ran. A hop through the Pi is not shown yet ([CONTRIBUTING.md](CONTRIBUTING.md#linux-lab)). With the relay running, the window app declines to start and says why.
- Unchanged from 0.1.0: a hop through the PC is shown with iOS phones only; Windows sometimes does not start advertising until witchat restarts; a PC cannot discover an iPhone while bitchat is in the background there; Wi-Fi Aware-only phones do not appear; one copy per PC; Windows can keep a stuck Bluetooth connection after a restart (witchat offers "reset Bluetooth").
- Windows: the binary is still unsigned, so the first start warns you. Steps: [docs/WINDOWS.md](docs/WINDOWS.md#unsigned-download-smartscreen-and-defender) and [README.md](README.md#first-run-the-warnings). Check the hash first. Do not turn Defender off.

More limits, unchanged between releases: [README.md](README.md#honest-limits).

**Check your download**

- The archive: its hash is in `SHA256SUMS.txt` on this release page.
- Windows: `Get-FileHash witchat.exe` must match `witchat.exe.sha256`.
- Linux: `sha256sum -c witchat.sha256`.

## 0.1.0 (2026-10-22)

First public release of witchat 🧙‍♀️, an independent Windows and Linux client for the bitchat Bluetooth mesh. Not official, and not affiliated with the bitchat project.

**What you get**

- A real mesh peer: `#mesh`, relaying with the same timing and TTL rules as iOS, fragments and gossip sync. Witchat connects out to phones and, where the adapter allows it, lets phones connect in.
- Private messages with Noise end-to-end encryption, delivered and read receipts, a 24 h encrypted outbox, a Nostr fallback for mutual favorites, and a sealed copy a trusted peer can carry when no relay has accepted the message.
- Location channels, files and voice notes, opt-in Tor, the tray, notifications that never show message text, QR verification and a panic wipe.
- `witchat --relay`: a headless relay node for a PC or Linux box left on.
- The full list is in [README.md](README.md#what-it-does).

**Known issues**

- Two phones relaying through the PC has been shown once with iOS phones; not yet with Android.
- Windows sometimes does not start advertising, so the footer stays "central-only" until you quit and open witchat again. Phones can still be reached, because witchat connects out to them.
- Linux: the GATT server (phones connecting in) and the relay user service build and pass tests, but have not been run with a phone on a real Linux desktop. Reports are welcome ([CONTRIBUTING.md](CONTRIBUTING.md#linux-lab)).
- A PC cannot discover an iPhone while bitchat is in the background there. Open bitchat on the phone once; the link then keeps working in the background.
- Phones that only see each other over Wi-Fi Aware do not appear.
- One copy per PC: the window app and `--relay` share the Bluetooth adapter, so a second copy refuses to start.
- Windows: after quitting and restarting witchat, Windows can keep a stuck connection to the phones, so they never reappear. witchat spots this and offers "reset Bluetooth", which turns the radio off and on and restarts witchat (headphones drop for a few seconds). The same button is on the Debug tab, and `witchat --ble-links` shows whether Windows still holds a phone. A headless `--relay` on Windows resets once by itself.
- Windows: the binary is unsigned, so the first start warns you. The browser may call the zip uncommon, SmartScreen says "Windows protected your PC" (**More info → Run anyway**), and Defender may say "Risky action blocked" if the folder is on the Desktop or in OneDrive (**Protection history → Allow on device**). Check the hash below first. A match means this is the file from this release. Do not turn Defender off. Steps: [docs/WINDOWS.md](docs/WINDOWS.md#unsigned-download-smartscreen-and-defender) and [README.md](README.md#first-run-the-warnings).

More limits, unchanged between releases: [README.md](README.md#honest-limits).

**Check your download**

- The archive: its hash is in `SHA256SUMS.txt` on this release page.
- Windows: `Get-FileHash witchat.exe` must match `witchat.exe.sha256`.
- Linux: `sha256sum -c witchat.sha256`.

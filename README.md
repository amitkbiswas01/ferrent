# Ferrent

A BitTorrent client for Linux, written in Rust, with the feature set of
Transmission. One program: a desktop window, plus a command line that also
runs without a window.

![Ferrent desktop window](docs/screenshot-desktop.png)

Everything is Rust. Building it needs only the Rust toolchain and the C
compiler that Rust already uses for linking: no GTK, Qt, OpenSSL or other
`-dev` packages. At runtime it uses the X11/Wayland and OpenGL libraries every
Linux desktop already has.

## Features

| Area | What you get |
|---|---|
| Adding | `.torrent` files, magnet links, http(s) URLs, bare info hashes; drag and drop; paste with Ctrl+V |
| Add dialog | Choose the download folder and which files to fetch before anything is written; optionally delete the `.torrent` file once added |
| Peer discovery | Trackers (HTTP and UDP), DHT, PEX, local peer discovery (LAN) |
| Transport | TCP and µTP; UPnP port forwarding |
| Control | Start, stop, "start now" (skip the queue), verify local data, remove (optionally delete files) |
| Files | Pick which files to download, when adding or later |
| Queue | Limit how many torrents download at once; reorder the queue |
| Seeding | Stop at a ratio (global or per torrent), or after N idle minutes |
| Speed | Download/upload limits, alternative "turtle" limits, turtle schedule by time and weekday |
| Automation | Watch folder: new `.torrent` files are added, then renamed `*.torrent.added` (or deleted, if you choose) |
| Create | Make `.torrent` files from a file or folder, and start seeding at once |
| Details | General info, per-file progress, peers, each tracker's last answer or error, copy magnet link |
| Other | Blocklist URL (P2P format, plain or gzip), desktop notifications, ratios that survive restarts, single instance |
| Command line | `ferrent` commands control the running app or a windowless daemon over a private socket, not a network port |
| Look | Black and white, light or dark: follows your desktop's setting, or pick one with the theme button. In the list, the line under each torrent is its progress bar |

## Install

### Debian, Ubuntu and derivatives

Download the `.deb` for your machine (`amd64` or `arm64`) from the
[latest release](https://github.com/amitkbiswas01/ferrent/releases/latest),
then:

```bash
sudo apt install ./ferrent_*.deb
```

The package adds Ferrent to the app menu and registers it for magnet links and
`.torrent` files. It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, or
later). The release also has plain `.tar.gz` builds and a `SHA256SUMS` file.

### Updating

Choose **☰ → Check for updates…**. When a newer release exists, Ferrent shows
its notes and can download and install it: it checks the package's signature,
installs it with apt (your system asks for your password), and restarts. To be
told about new releases at startup, turn on **Preferences → Desktop → Check for
updates when Ferrent starts**; it is off by default, since it contacts
github.com.

In-app updates work for the `.deb` package, from version 0.2.0 on. Other copies
show the release page instead; update those the way you installed them.

### From source

Install Rust from <https://rustup.rs>, then from a clone of this repository:

```bash
cargo install --path .
```

This puts `ferrent` in `~/.cargo/bin`. To build without installing, run
`cargo build --release`; the program is then `target/release/ferrent`.

To add a source build to the app menu and make it open magnet links and
`.torrent` files from your browser:

```bash
ferrent install-desktop
```

This writes `~/.local/share/applications/ferrent.desktop` and an icon, and sets
Ferrent as the default app for `x-scheme-handler/magnet` and
`application/x-bittorrent` with `xdg-mime`.

## Use

### Desktop app

```bash
ferrent
```

- Add `.torrent` files with **Open** (Ctrl+O) or by dropping them on the window.
- Add magnet links with **Magnet** (Ctrl+U), or copy one and press Ctrl+V.
- Right-click a torrent for more actions. Select one to see its details.
- The line under each torrent fills as it downloads: solid while it is
  working, gray once it is done or waiting.
- Switch between light and dark with the button left of ⚙. "Match system"
  follows your desktop's light/dark setting.
- Settings are under ⚙ (Preferences).

If Ferrent is already running, `ferrent some.torrent` hands the file to the open
window instead of starting a second copy.

### Without a window

```bash
ferrent daemon
```

This runs Ferrent with no window. Control it with the commands below, for
example over SSH on a server. To run it as a user service:

```ini
# ~/.config/systemd/user/ferrent.service
[Unit]
Description=Ferrent BitTorrent daemon

[Service]
ExecStart=%h/.cargo/bin/ferrent daemon
Restart=on-failure

[Install]
WantedBy=default.target
```

```bash
systemctl --user enable --now ferrent
```

### Command line

These commands talk to the running app or daemon:

```bash
ferrent add 'magnet:?xt=urn:btih:…' ~/Downloads/debian.torrent
ferrent list
ferrent status
ferrent stop 3
ferrent start all
ferrent start 4 --now          # skip the queue
ferrent verify 2
ferrent remove 5 --delete-data
ferrent alt-speed on
```

Creating a torrent does not need a running instance:

```bash
ferrent create ~/Videos/talk.mp4 -t udp://tracker.example.org:1337/announce -o talk.torrent
```

Run `ferrent --help` or `ferrent <command> --help` for all options.

## Files

| Path | Contents |
|---|---|
| `~/.config/ferrent/settings.json` | Preferences (edit while Ferrent is closed) |
| `~/.local/share/ferrent/session/` | Torrent list and fast-resume data |
| `~/.local/share/ferrent/torrents.json` | Queue order, ratios, dates, per-torrent seed rules |
| `~/.local/share/ferrent/update/` | A downloaded update, until it is installed |

Network settings (port, µTP, UPnP, DHT, LSD, peer limit, blocklist) apply after
a restart. The default port is 27413. While Ferrent runs, `$XDG_RUNTIME_DIR/ferrent/control.sock` is the
socket the `ferrent` commands use.

## A download does not start

If the list shows **Tracker error**, the tracker answered with an error or did
not answer at all; the Trackers tab shows its message. Private trackers often
accept only clients on their own list and may refuse Ferrent. Ferrent always
identifies itself as Ferrent (`Ferrent/<version>`, peer ID `-FE…-`), so ask the
tracker's staff whether they allow it.

## Security

The control socket is the one part other programs on your computer can reach.
It is protected as follows:

- **No network port.** The `ferrent` command and a second launch of the app
  talk to the running instance over a Unix socket,
  `$XDG_RUNTIME_DIR/ferrent/control.sock`. Other computers and web pages in
  your browser cannot reach it.
- **Same user only.** The socket's folder is readable only by you, and Ferrent
  refuses to use it otherwise. The server also checks each connection's user
  and drops connections from anyone else.
- **Untrusted names.** Torrent and file names come from strangers. The CLI
  strips control characters and desktop notifications escape markup. Torrents
  whose top-level name starts with a dot are refused, so a torrent cannot
  replace `~/.bashrc` or files in `~/.config` when the download folder is your
  home folder. For the same reason, a torrent
  named `bin` is refused when downloading straight into your home folder.
- **Files.** `settings.json` and the torrent list are readable only by you.
- **Updates.** Every release file is signed with an Ed25519 key that only the
  release workflow can use. The public key is built into Ferrent, which
  installs a downloaded update only if its signature matches. A changed or
  replaced package is refused before anything runs as root. Ferrent contacts
  github.com only when you check for updates, or at startup if you turned that
  on.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## How it is built

```
src/
  main.rs       Command line; starts the GUI, the daemon, or a CLI command
  engine.rs     Wraps a librqbit session: queue, seed limits, schedule, watch folder, stats
  settings.rs   Settings and XDG paths
  control.rs    Unix-socket control channel: server, and the client the CLI
                and the single-instance hand-off use
  trackers.rs   Last answer or error of each tracker, read from librqbit's log events
  desktop.rs    .desktop entry, icon, magnet/MIME registration
  gui/          egui desktop app: main window, details panel, dialogs, preferences
assets/
  icon.svg      App icon (icon.png is the same icon for the window)
  ferrent.desktop  Menu entry (packaged as is; install-desktop adapts it)
```

The BitTorrent protocol work (peer wire, piece picking, trackers, DHT, PEX,
µTP, UPnP, magnet metadata) is done by
[librqbit](https://github.com/ikatson/rqbit). Ferrent adds the
Transmission-style client on top. The desktop UI uses
[egui](https://github.com/emilk/egui).

## Not supported yet

Compared with Transmission, these are missing:

- Protocol encryption (MSE/PE). librqbit does not implement it, so peers that
  require encryption will not connect.
- File priorities (high/normal/low). Files can only be downloaded or skipped.
- Per-torrent speed limits, and a separate seeding queue.
- Moving a torrent's data to another folder, and a separate "incomplete" folder.
- Seeds and leechers per tracker, and editing trackers.
- Transmission RPC compatibility: remote apps made for Transmission do not work.
- Web seeds and WebTorrent (WebRTC) peers.
- A magnet link whose only peers are on your LAN (no DHT, no trackers) can
  take up to 5 minutes to start: Ferrent reads the file list before it adds
  the torrent, and that lookup waits for the seeder's next LAN announcement.
- A system tray icon.

## Development

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

Build the Debian package (needs `cargo install cargo-deb`):

```bash
cargo deb
```

The package lands in `target/debian/`. To publish a release, set the version
in `Cargo.toml`, add a `## <version>` section to [CHANGELOG.md](CHANGELOG.md)
(it becomes the release notes the updater shows), commit, then push a
matching tag. The release workflow builds `.deb` and `.tar.gz` files for
x86_64 and arm64 and attaches them:

```bash
git tag -a vX.Y.Z -m "Ferrent X.Y.Z" && git push origin vX.Y.Z
```

Releases must be signed, or the workflow stops. The private key lives in the
repository secret `FERRENT_SIGNING_KEY` (an Ed25519 key in PEM form); its
public half is `PUBLIC_KEY` in `src/update.rs`, and the workflow checks that
the two match. To make a new key pair (old releases then cannot update past
the change):

```bash
openssl genpkey -algorithm ed25519 -out signing-key.pem
openssl pkey -in signing-key.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n'
```

To test the updater against a local server, debug builds read
`FERRENT_UPDATE_API` (URL of a JSON file shaped like GitHub's "latest release"
answer) and `FERRENT_UPDATE_PKEXEC` (a stand-in for `pkexec`). Release builds
ignore both.

Run with more logging:

```bash
RUST_LOG=ferrent=debug,librqbit=info cargo run
```

To try two instances on one computer (one seeding, one downloading), give each
its own folders with `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_RUNTIME_DIR`,
and a `settings.json` that sets `download_dir` and `peer_port`. They find
each other through local peer discovery.

## License

Ferrent is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution you submit for
inclusion in Ferrent, as defined in the Apache-2.0 license, is dual licensed as
above, without any additional terms or conditions.

Ferrent is not affiliated with the Transmission project.

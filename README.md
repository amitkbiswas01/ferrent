# Ferrent

A BitTorrent client for Linux, written in Rust, with the feature set of
Transmission. One program, three ways to use it: a desktop window, a web UI,
and a command line.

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
| Details | General info, per-file progress, peers, trackers, copy magnet link |
| Other | Blocklist URL (P2P format, plain or gzip), desktop notifications, ratios that survive restarts, single instance |
| Remote | Web UI and JSON API (optional password), `ferrent` CLI commands |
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

In-app updates work for the `.deb` package, in versions after 0.1.0. Other copies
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

### Web UI and headless use (server, NAS)

```bash
ferrent daemon
```

Then open <http://127.0.0.1:9095/>. The desktop app serves the same web UI
while it runs. It follows your browser's light/dark setting; the theme button
(Auto, Light, Dark) overrides that in this browser.

![Ferrent web UI](docs/screenshot-web.jpg)

To reach it from other computers, set a username and password and turn on
**Allow access from other computers** in Preferences → Remote (or in the
settings file, below), then restart. Without a password, remote access stays
off.

To run it as a user service:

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

Network settings (port, µTP, UPnP, DHT, LSD, peer limit, blocklist) and the
remote access settings apply after a restart.

## Security

The control API and web UI are the parts other programs can reach. They are
protected as follows:

- **Local by default.** The API listens on 127.0.0.1 only. It listens on the
  network only when remote access is on and a password is set.
- **Same user only.** Without a password, only programs of the same Linux user
  may connect; Ferrent checks the owner of each connection in `/proc/net/tcp`.
  The CLI does the same check the other way: it never sends commands or the
  password to a program of another user that took the port first.
- **Password.** With a password, every request needs HTTP basic auth. After 5
  wrong passwords, an address has to wait a minute.
- **Browsers.** Every state-changing request needs an `X-Requested-By` header,
  so other websites open in your browser cannot drive the API (CSRF). In local
  mode, requests with a non-loopback `Host` header are refused (DNS rebinding).
  Pages are served with a strict Content-Security-Policy and may not be framed.
- **Untrusted names.** Torrent and file names come from strangers. The web UI
  only ever inserts them as text; the CLI strips control characters; desktop
  notifications escape markup. Torrents whose top-level name starts with a dot
  are refused, so a torrent cannot replace `~/.bashrc` or files in `~/.config`
  when the download folder is your home folder. For the same reason, a torrent
  named `bin` is refused when downloading straight into your home folder.
- **Files.** `settings.json` (which may hold the password) is readable only by
  you.
- **Updates.** Every release file is signed with an Ed25519 key that only the
  release workflow can use. The public key is built into Ferrent, which
  installs a downloaded update only if its signature matches. A changed or
  replaced package is refused before anything runs as root. Ferrent contacts
  github.com only when you check for updates, or at startup if you turned that
  on.

Remote access uses HTTP, not HTTPS, so the password crosses the network
unencrypted. Use it on trusted networks, or put Ferrent behind a reverse proxy
with TLS.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## How it is built

```
src/
  main.rs       Command line; starts the GUI, the daemon, or a remote command
  engine.rs     Wraps a librqbit session: queue, seed limits, schedule, watch folder, stats
  settings.rs   Settings and XDG paths
  web.rs        axum server: JSON API, embedded web UI, access checks
  localuser.rs  Which user owns a local TCP connection (/proc/net/tcp)
  client.rs     HTTP client for the CLI and the single-instance hand-off
  desktop.rs    .desktop entry, icon, magnet/MIME registration
  gui/          egui desktop app: main window, details panel, dialogs, preferences
assets/
  web/          Web UI (plain HTML, CSS and JavaScript; no build step)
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
- Tracker status (last announce, seeds/leechers per tracker), and editing trackers.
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
in `Cargo.toml`, commit, then push a matching tag; the release workflow builds
`.deb` and `.tar.gz` files for x86_64 and arm64 and attaches them:

```bash
git tag v0.1.0 && git push origin v0.1.0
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
its own folders and ports with `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and a
`settings.json` that sets `download_dir`, `rpc_port` and `peer_port`. They find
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

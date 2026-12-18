# Development

Ferrent lives at
[github.com/amitkbiswas01/ferrent](https://github.com/amitkbiswas01/ferrent).
To contribute, fork it and open a pull request.

## Build and test

You need [Rust](https://rustup.rs) and a C compiler.

```bash
cargo run
cargo test
cargo fmt
cargo clippy --all-targets -- -D warnings
```

To build the Debian package:

```bash
cargo install cargo-deb
cargo deb
```

The package lands in `target/debian/`.

## How it is built

[librqbit](https://github.com/ikatson/rqbit) does the BitTorrent protocol work:
peers, pieces, trackers, DHT and magnet links. Ferrent adds the client on top:
the queue, seeding limits, schedule, watch folder, window and command line. The
window uses [egui](https://github.com/emilk/egui).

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

## Run two copies on one computer

Give each its own folders, with different ports in their `settings.json`:

```bash
export XDG_CONFIG_HOME=/tmp/b/config XDG_DATA_HOME=/tmp/b/data XDG_RUNTIME_DIR=/tmp/b/run
mkdir -p -m 700 $XDG_RUNTIME_DIR $XDG_CONFIG_HOME/ferrent
echo '{"download_dir": "/tmp/b/downloads", "peer_port": 27414}' > $XDG_CONFIG_HOME/ferrent/settings.json
cargo run -- daemon
```

They find each other through local discovery.

## Publish a release

Set the version in `Cargo.toml`, add a `## <version>` section to `CHANGELOG.md`
(it becomes the release notes the updater shows), commit, then push a matching
tag. The release workflow builds `.deb` and `.tar.gz` files for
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

## Improve this site

Each page has a pencil icon at the top right that opens it for editing on
GitHub. To preview changes, install
[mdBook](https://rust-lang.github.io/mdBook/) 0.5 and run:

```bash
mdbook serve docs --open
```

Every change to `docs/` on `main` is published automatically.

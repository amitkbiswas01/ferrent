# Install and update

Ferrent runs on Linux, on x86_64 and arm64 machines.

## Debian, Ubuntu and derivatives

You need Ubuntu 22.04, Debian 12 or later (glibc 2.35 or newer).

1. Download the `.deb` for your machine from the
   [latest release](https://github.com/amitkbiswas01/ferrent/releases/latest):
   `amd64` for most computers, `arm64` for ARM ones.
2. Install it from the folder you saved it in:

   ```bash
   sudo apt install ./ferrent_*.deb
   ```

This adds Ferrent to the app menu and registers it for magnet links and
`.torrent` files.

## Other distributions

Each [release](https://github.com/amitkbiswas01/ferrent/releases/latest) also
has plain `.tar.gz` builds and a `SHA256SUMS` file to check downloads against.
Unpack the archive, put `ferrent` in a folder on your `PATH`, then
[add it to the app menu](#add-it-to-the-app-menu).

## From source

Install Rust from <https://rustup.rs>, then:

```bash
git clone https://github.com/amitkbiswas01/ferrent
cd ferrent
cargo install --path .
```

This puts `ferrent` in `~/.cargo/bin`. No GTK, Qt, OpenSSL or other `-dev`
packages are needed.

### Add it to the app menu

The `.deb` does this for you. For other installs, run:

```bash
ferrent install-desktop
```

It writes `~/.local/share/applications/ferrent.desktop` and an icon, and makes
Ferrent the default app for magnet links and `.torrent` files.

## Update

Choose **☰ → Check for updates…**. If there is a newer release, Ferrent shows
what changed and can install it. It checks the package's signature, installs it
with apt, which asks for your password, and restarts.

To hear about new releases at startup, turn on **Preferences → Desktop → Check
for updates when Ferrent starts**. It is off by default because it contacts
github.com.

Installing from inside the app works for the `.deb` package, from version 0.2.0
on. Other installs show the release page instead; update those the way you
installed them.

Past changes are in the [changelog](changelog.md).

## Uninstall

```bash
sudo apt purge ferrent
```

Your downloads stay where they are. Ferrent's own settings and torrent list
stay too, in the folders listed under [Files](settings.md#files); delete those
if you no longer want them.

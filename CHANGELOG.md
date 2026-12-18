# Changelog

Each release's section here becomes its release notes on GitHub, which the
in-app updater shows before installing.

## Unreleased

- Tracker errors are now visible. A download that gets no peers because its
  trackers refuse it or do not answer shows **Tracker error** in the list and
  in `ferrent list`, and the Trackers tab shows each tracker's last answer.
- Ferrent now identifies itself to trackers and peers as Ferrent instead of as
  its library, rqbit.
- The default port is now 27413. The old one, 51413, is also Transmission's
  default, so the two clashed when both ran. If you saved your preferences
  before, your port stays as it was: change it in Preferences → Network.
- `ferrent list | head` no longer crashes.

## 0.2.1

- The app icon is now black and white, to match the new look. Your dock or
  app menu may show the old icon until you log out and back in.

## 0.2.0

- New look: black and white, with light and dark themes. Ferrent follows your
  desktop's light/dark setting, or pick one with the theme button next to ⚙.
- The line under each torrent is now its progress bar: solid while it
  downloads, gray once it is done or waiting. The Files tab shows progress
  the same way.
- In-app updates for the `.deb` package: **☰ → Check for updates…** downloads
  the new release, checks its signature and installs it with apt. Optionally
  check at startup (Preferences → Desktop).
- Option to delete `.torrent` files after adding them, in the add dialog and
  in Preferences. It also applies to the watch folder and `ferrent add`.
- Removed the web UI and remote access. The `ferrent` commands and
  `ferrent daemon` now talk to the app over a private socket in
  `$XDG_RUNTIME_DIR/ferrent/` instead of port 9095, so nothing listens on the
  network. The old `rpc_port`, `rpc_remote_access`, `rpc_username` and
  `rpc_password` settings are ignored.

## 0.1.0

First release.

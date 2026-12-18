# Security

To report a vulnerability, please use
[GitHub's private reporting](https://github.com/amitkbiswas01/ferrent/security)
rather than a public issue.

## Controlling Ferrent

The `ferrent` command talks to the running app through a Unix socket, not a
network port. Other computers, and web pages in your browser, cannot reach it.
Only your own user can: the socket's folder is private, and Ferrent checks who
connects.

The BitTorrent port is open to the network, as in any BitTorrent client.

## Torrents from strangers

Names in a torrent are chosen by whoever made it, so Ferrent does not trust
them.

- It refuses torrents whose top-level name starts with a dot. Otherwise a
  torrent could replace `~/.bashrc` if you download to your home folder.
- For the same reason, it refuses one named `bin` in your home folder.
- It removes control characters before printing names in a terminal, and escapes
  markup in desktop notifications.

## Updates

Every release file is signed. The matching public key is built into Ferrent,
which installs an update only if its signature is valid. A changed package is
refused before anything runs as root.

Ferrent contacts github.com only when you check for updates, or at startup if
you turned that on.

## Your files

Settings and the torrent list are readable only by you.

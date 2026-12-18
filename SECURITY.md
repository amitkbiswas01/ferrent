# Security policy

## Reporting a vulnerability

Please do not open a public issue for security problems. Use GitHub's private
reporting instead: open the repository's **Security** tab and choose
**Report a vulnerability**.

Include what you found, how to reproduce it, and which version or commit you
tested. You should get a first reply within a week.

## Scope

Ferrent is a desktop BitTorrent client for Linux. These are in scope:

- The control socket (`src/control.rs`): access by other users on the same
  computer, or any way to reach it from the network or a web page.
- Handling of untrusted torrents, magnet links and peer data in this project's
  code: files written outside the download folder, crashes, escape sequences.
- The CLI and desktop integration (`ferrent install-desktop`).
- The updater (`src/update.rs`): any way to get an unsigned or altered package
  installed, or to run something else as root.

Bugs in the BitTorrent engine itself belong to
[librqbit](https://github.com/ikatson/rqbit); report them there, and feel free
to tell us too.

## Design notes

See [Security](https://amitkbiswas01.github.io/ferrent/security.html) in the
documentation for how the control socket, torrent names, saved files and updates
are protected.

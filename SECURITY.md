# Security policy

## Reporting a vulnerability

Please do not open a public issue for security problems. Use GitHub's private
reporting instead: open the repository's **Security** tab and choose
**Report a vulnerability**.

Include what you found, how to reproduce it, and which version or commit you
tested. You should get a first reply within a week.

## Scope

Ferrent is a desktop and home-server BitTorrent client. These are in scope:

- The local control API and web UI (`src/web.rs`, `assets/web/`): access
  without the password, access by other users on the same computer, CSRF,
  DNS rebinding, script injection through torrent or file names.
- Handling of untrusted torrents, magnet links and peer data in this project's
  code: files written outside the download folder, crashes, escape sequences.
- The CLI and desktop integration (`ferrent install-desktop`).
- The updater (`src/update.rs`): any way to get an unsigned or altered package
  installed, or to run something else as root.

Bugs in the BitTorrent engine itself belong to
[librqbit](https://github.com/ikatson/rqbit); report them there, and feel free
to tell us too.

## Design notes

See "Security" in the [README](README.md#security) for what the web UI and
control API protect against, and what they do not.

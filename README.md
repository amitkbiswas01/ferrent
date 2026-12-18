# Ferrent

A BitTorrent client for Linux, written in Rust, with the feature set of
Transmission. One program: a desktop window, plus a command line that also
runs without a window.

**[Documentation](https://amitkbiswas01.github.io/ferrent/)** ·
[Download](https://github.com/amitkbiswas01/ferrent/releases/latest) ·
[Changelog](CHANGELOG.md)

![Ferrent desktop window](docs/src/images/screenshot.png)

- `.torrent` files, magnet links, DHT, peer exchange, local discovery, µTP and
  UPnP
- Download queue, seeding limits, speed limits with a schedule, watch folder
- Light and dark themes, in plain black and white
- `ferrent daemon` and a command line for use without a window
- Signed updates from inside the app

Some things Transmission has are
[still missing](https://amitkbiswas01.github.io/ferrent/limitations.html).

## Install

On Debian, Ubuntu and derivatives, download the `.deb` from the
[latest release](https://github.com/amitkbiswas01/ferrent/releases/latest),
then:

```bash
sudo apt install ./ferrent_*.deb
```

From source, with [Rust](https://rustup.rs) installed:

```bash
cargo install --path .
```

No GTK, Qt, OpenSSL or other `-dev` packages are needed. See
[Install and update](https://amitkbiswas01.github.io/ferrent/install.html) for
other distributions and updating.

## Contributing

[Development](https://amitkbiswas01.github.io/ferrent/development.html) explains
how to build, test and release Ferrent. The documentation's source is in
[`docs/`](docs/src). To report a vulnerability, see [SECURITY.md](SECURITY.md).

## License

Ferrent is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution you submit for
inclusion in Ferrent, as defined in the Apache-2.0 license, is dual licensed as
above, without any additional terms or conditions.

Ferrent is not affiliated with the Transmission project.

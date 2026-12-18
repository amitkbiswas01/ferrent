# Ferrent

A BitTorrent client for Linux, with a desktop window and a command line. It has
the feature set of Transmission, is written in Rust, and is free and open
source.

[Install Ferrent](install.md) or
[see the source on GitHub](https://github.com/amitkbiswas01/ferrent).

![The Ferrent window: a torrent list with progress lines, and file details below](images/screenshot.png)

## What it does

| Area | What you get |
|---|---|
| **Adding** | `.torrent` files, magnet links, web links and info hashes. Choose the folder and files before anything is written. |
| **Finding peers** | Trackers (HTTP and UDP), DHT, peer exchange, and local discovery on your network. |
| **Queue** | Limit how many torrents download at once, and reorder them. |
| **Speed** | Download and upload limits, plus alternative limits on a schedule. |
| **Seeding** | Stop at a ratio, or after some idle minutes. |
| **Automation** | Watch a folder and add new `.torrent` files from it. |
| **Creating** | Make a `.torrent` from a file or folder and seed it at once. |
| **Without a window** | Run as a daemon and control it with the `ferrent` command. |

Some things Transmission has are still missing. See
[Limitations](limitations.md).

## License

Ferrent is available under the
[MIT](https://github.com/amitkbiswas01/ferrent/blob/main/LICENSE-MIT) or
[Apache 2.0](https://github.com/amitkbiswas01/ferrent/blob/main/LICENSE-APACHE)
license, at your option. It is not affiliated with the Transmission project.

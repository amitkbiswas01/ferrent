# Command line

The `ferrent` command controls the running app, or a daemon without a window.

## Commands

| Command | What it does |
|---|---|
| `ferrent add <items>` | Add `.torrent` files, magnet links or web links. `--paused` adds them without starting. |
| `ferrent list` | List torrents with their ids. |
| `ferrent status` | Show speeds, port and DHT nodes. |
| `ferrent start <ids>` | Start torrents. `--now` skips the queue. |
| `ferrent stop <ids>` | Stop torrents. |
| `ferrent verify <ids>` | Check downloaded data again. |
| `ferrent remove <ids>` | Remove torrents from the list. `--delete-data` **also deletes the downloaded files**. |
| `ferrent alt-speed on` | Turn the alternative speed limits `on` or `off`. |
| `ferrent create <path>` | Make a `.torrent` file. |
| `ferrent daemon` | Run without a window. |

`<ids>` are the numbers from `ferrent list`, or `all`. For every option, run
`ferrent --help` or `ferrent <command> --help`.

```bash
ferrent add ~/Downloads/debian.torrent
ferrent list
ferrent stop 3
ferrent start all
```

Put magnet links in single quotes, since they contain `&`:

```bash
ferrent add 'magnet:?xt=urn:btih:…'
```

## Create a torrent

This works without a running instance:

```bash
ferrent create ~/Videos/talk.mp4 -t udp://tracker.example.org:1337/announce -o talk.torrent
```

Repeat `-t` for more trackers. Ferrent prints the magnet link when it is done.

## Run without a window

```bash
ferrent daemon
```

This suits a server you reach over SSH. Press Ctrl+C to stop it. Only one copy
runs at a time, so close the desktop app first.

### As a service

Save this as `~/.config/systemd/user/ferrent.service`:

```ini
[Unit]
Description=Ferrent BitTorrent daemon

[Service]
ExecStart=/usr/bin/ferrent daemon
Restart=on-failure

[Install]
WantedBy=default.target
```

If you installed from source, use `%h/.cargo/bin/ferrent` instead of
`/usr/bin/ferrent`. Then start it, now and at each login:

```bash
systemctl --user enable --now ferrent
```

To keep it running while you are logged out, as on a server:

```bash
loginctl enable-linger
```

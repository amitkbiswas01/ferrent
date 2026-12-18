# Settings and files

Open the settings with ⚙ in the toolbar.

## Preferences

| Tab | Settings |
|---|---|
| **Downloading** | Download folder, whether new torrents start and show the add dialog, watch folder, and how many torrents download at once (5 by default) |
| **Seeding** | Stop at a ratio, or after some idle minutes. Both are off by default. A torrent's **Options** tab can override the ratio. |
| **Speed** | Download and upload limits, and the alternative limits with their schedule |
| **Network** | Port, UPnP, µTP, DHT, local discovery, peers per torrent (60 by default), and a blocklist |
| **Desktop** | Notifications, and checking for updates at startup |

Network settings take effect after you restart Ferrent.

### Port

Ferrent listens for peers on port **27413**. With UPnP on, it asks your router
to forward that port. If your router does not support UPnP, forward it there
yourself for better speeds.

Versions before 0.3.0 used 51413. If you saved your preferences in one of
those, you still have the old port.

### Blocklist

Give the web address of a list in P2P format (`name:first-last`), plain or
gzipped. Ferrent does not connect to the addresses on it.

## Files

| Path | Contents |
|---|---|
| `~/.config/ferrent/settings.json` | Preferences. Edit it only while Ferrent is closed. |
| `~/.local/share/ferrent/session/` | Torrent list and resume data |
| `~/.local/share/ferrent/torrents.json` | Queue order, ratios, dates and seeding rules |
| `~/.local/share/ferrent/update/` | A downloaded update, until it is installed |
| `$XDG_RUNTIME_DIR/ferrent/control.sock` | The socket the `ferrent` command uses, while Ferrent runs |

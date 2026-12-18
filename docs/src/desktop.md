# Desktop app

Start Ferrent from the app menu, or run:

```bash
ferrent
```

If Ferrent is already running, this brings its window to the front.
`ferrent some.torrent` hands the file to the open window.

## Add torrents

- **Open** (Ctrl+O) picks `.torrent` files. You can also drop them on the window.
- **Magnet** (Ctrl+U) takes a magnet link. You can also copy one and press
  Ctrl+V.

A dialog then lets you choose the download folder and which files to fetch.
Nothing is written before you confirm. The dialog can also delete the
`.torrent` file once it is added.

To add torrents without doing anything, turn on the watch folder under
**Preferences → Downloading**. New `.torrent` files in that folder are added,
then renamed to `*.torrent.added`, or deleted if you prefer.

## The torrent list

The line under each torrent is its progress bar. It is solid while the torrent
is working and gray once it is done or waiting.

Right-click a torrent to start or stop it, skip the queue, move it in the queue,
verify its data, open its folder, copy its magnet link or remove it.
Double-click it to open its folder.

Select a torrent to see its details below the list:

| Tab | Shows |
|---|---|
| **General** | Status, speed, ratio, location and info hash |
| **Files** | Progress of each file, and which files to download |
| **Peers** | The peers you are connected to |
| **Trackers** | Each tracker's last answer or error |
| **Options** | When this torrent stops seeding |

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Ctrl+O | Open `.torrent` files |
| Ctrl+U | Add a magnet link |
| Ctrl+V | Add the link you copied |
| Ctrl+A | Select all torrents |
| Delete | Remove the selected torrents |
| Ctrl+Q | Quit |

## Create a torrent

Choose **☰ → Create torrent…**, pick a file or folder, and add trackers if you
want them. Ferrent can start seeding it at once.

## Light and dark

The button left of ⚙ switches between light and dark. **Match system** follows
your desktop's setting.

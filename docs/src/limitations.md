# Limitations

Compared with Transmission, Ferrent does not have these yet:

- **Protocol encryption.** Peers that require it cannot connect.
- **File priorities.** You can download or skip a file, but not rank it.
- **Speed limits per torrent**, and a separate seeding queue.
- **Moving a torrent's data**, or a separate folder for unfinished downloads.
- **Editing trackers**, and seed and peer counts per tracker.
- **Remote control apps.** Apps made for Transmission do not work with Ferrent.
- **Web seeds and WebTorrent peers.**
- **A system tray icon.**

A magnet link whose only peers are on your own network can take up to 5 minutes
to start, if it has no trackers and DHT finds nobody. Ferrent has to wait for the
next local announcement to read the file list.

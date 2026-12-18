# Troubleshooting

## A download shows "Tracker error"

None of the torrent's trackers work: each one answered with an error or did not
answer. Select the torrent and open the **Trackers** tab to read the message.

- **The tracker refuses the client.** Private trackers often accept only the
  clients on their own list. Ferrent always identifies itself as Ferrent, so ask
  the tracker's staff whether they allow it.
- **No reply, or a connection error.** The tracker may be down. Ferrent keeps
  trying, and the message goes away once the tracker answers.

This needs version 0.3.0 or later. Older versions show only "Downloading" at
0 B/s.

## A download stays at 0 B/s without an error

- **Nobody is sharing it.** The **General** tab shows how many peers are known
  and connected.
- **The peers require encryption.** Ferrent does not support protocol encryption
  yet, so it cannot connect to them.
- **It is waiting in the queue.** Right-click it and choose **Start now** to skip
  the queue.

## Ferrent and another client clash

Two programs cannot share a port. If both use the same one, change it in one of
them: in Ferrent, under **Preferences → Network → Incoming port**. Then restart
Ferrent.

## Magnet links open in another app

Make Ferrent the default app for them:

```bash
xdg-mime default ferrent.desktop x-scheme-handler/magnet
```

## "no running instance found"

Commands such as `ferrent list` talk to a running Ferrent. Start the app or
`ferrent daemon` first, as the same user.

## Report a problem

Start Ferrent from a terminal with more logging, and repeat what went wrong:

```bash
RUST_LOG=ferrent=debug,librqbit=info ferrent
```

Then [open an issue](https://github.com/amitkbiswas01/ferrent/issues) with your
Ferrent version (`ferrent --version`) and the output.

> [!WARNING]
> Private trackers put a personal passkey in their web addresses. Remove it from
> anything you post.

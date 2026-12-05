# Kiosk setup

[Back to the README](../README.md)

Run the page in an Edge kiosk, with remote debugging for inspection:

```
start msedge https://<your litfass host> --kiosk --edge-kiosk-type=public-browsing --remote-debugging-port=9222 --user-data-dir="C:\temp\kiosk_debug"
```

To inspect it remotely:

- Open a normal Edge or Chrome window.
- Type `edge://inspect` (or `chrome://inspect`) in the address bar.
- Click "Configure..." and make sure `localhost:9222` is in the list.
- Look under the "Remote Target" section. The kiosk page is listed there with an
  "inspect" link.

The network inspector shows which media the page loads from `/media` and which it loads
directly from its host (media on local or private addresses, see the
[FAQ](../README.md#faq)).

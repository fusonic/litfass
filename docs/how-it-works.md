# How Litfass works

[Back to the README](../README.md)

## Refresh

Each provider refreshes immediately at startup, then every `PROVIDER_SWAT_IO_REFRESH_SECS`,
and keeps its posts in memory. `GET /api/posts` answers from memory and never calls an
upstream.

A failed refresh keeps the last good result. If a follow-up page of a SWAT.io result fails,
the pages already read are used. At most 50 pages are read.

Until the first refresh finishes, `/api/posts` returns an empty list and the page retries
every 30 seconds. On later starts the [snapshot](#snapshot) fills the wall at once.

## Posts shown

Published posts from the configured channels within the last `PROVIDER_SWAT_IO_DAYS` days.
Only video, photo and (LinkedIn) document attachments are used.

The page shuffles posts on every load. A slide shows the post's first video, otherwise its
images (max. 20), otherwise only text.

## Videos and api.video

Every refresh lists all videos of the api.video account and matches them to post videos by
the metadata key `url`. Unmatched videos are uploaded once; api.video pulls and encodes
them. Until the MP4 is playable, and whenever api.video fails, the original is shown.

With the media proxy enabled, api.video delivers each MP4 only once; all displays are
served from the cache.

## PDF carousels

LinkedIn PDF carousels (SWAT.io attachment category `document`) are shown as galleries.
Litfass downloads the PDF through the media proxy and renders it to 1080 px wide JPEGs:
max. 20 pages, max. 50 MiB per PDF, one render at a time, about 1–2 seconds per document.

Pages are stored under `<MEDIA_PROXY_DIR>/pages/<sha256>/`, served at
`/media/pages/<key>/<n>.jpg` and rendered only once. Requires the media proxy.

## Media cache

With `MEDIA_PROXY_ENABLED`, image, profile picture and video URLs are rewritten to
`/media/<token>`.

- **No open proxy.** Only URLs referenced by the current snapshot are fetched (registry
  rebuilt on every refresh and when `feed.json` is loaded). Other tokens answer `404`
  unless already cached.
- **No local addresses.** The proxy never connects to `localhost`, `0.0.0.0/8`, loopback
  (`127/8`, `::1`), private (`10/8`, `172.16/12`, `192.168/16`), shared (`100.64/10`),
  link-local (`169.254/16`, `fe80::/10`), unique local (`fc00::/7`) or site-local
  (`fec0::/10`) addresses, including IPv4-mapped IPv6. IP literals and `*.localhost` are
  rejected up front; resolved addresses are filtered; redirects (max. five) must pass the
  same check. URLs on such addresses are not rewritten, so the display loads them
  directly.
- **Downloads.** Each miss is downloaded once, even with concurrent requests, streamed to
  the client and written atomically. Upstream cache headers are ignored; no forwarding
  headers are sent. Objects over 2 GiB are not cached.
- **Prefetch.** New media is downloaded after every refresh.
- **Range requests.** `206`, `ETag` and `Last-Modified` are supported.
- **Caching headers.** Successful responses are `Cache-Control: public, max-age=31536000,
  immutable`; errors are `no-store`.
- **Expiry.** At startup and hourly, files, metadata and rendered pages not referenced by
  the snapshot for `MEDIA_PROXY_MAX_AGE` days are deleted, as are leftovers of interrupted
  downloads and renders. Browser requests don't count as use.

## Snapshot

With the media proxy enabled, posts are written to `<MEDIA_PROXY_DIR>/feed.json` after each
refresh and loaded at startup, so the wall is filled even if SWAT.io is down.

## Frontend

- Slides rotate every 10 seconds; videos are muted and play to the end.
- A video is skipped if it fails, stalls for 15 seconds, or runs 15 seconds past its
  duration (5 minutes if unknown).
- Galleries show each image for 5 seconds (slide: `max(10 s, images × 5 s)`) with a counter
  such as `3 / 7`, and only preload the next slide. Broken images are dropped.
- After `FRONTEND_REFRESH_SECS` the page reloads at the next slide change.
- The font (DM Sans) is loaded from Bunny Fonts.

## Health check

`GET /_health` answers `200 OK` while the process serves requests; upstreams are not
checked. The image's `HEALTHCHECK` runs `litfass healthcheck`, which calls it.

## Logging

Logs go to stdout. Client IPs, user agents and tokens are never logged.

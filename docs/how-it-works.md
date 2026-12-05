# How Litfass works

[Back to the README](../README.md)

This page describes how Litfass behaves at runtime. For the module layout see
[Architecture](architecture.md); for the settings mentioned here see the
[Configuration](../README.md#configuration) section of the README.

## Providers and refresh

Each enabled provider refreshes on its own interval (`PROVIDER_SWAT_IO_REFRESH_SECS`),
starting immediately at startup, and keeps its posts in memory. `GET /api/posts`
answers from memory with a provider-neutral JSON list and never calls an upstream.

If a refresh fails, the last good result is kept and the error is logged. If a follow-up
page of a multi-page SWAT.io result fails, the posts of the pages already read are used.
SWAT.io pagination is followed up to 50 pages.

On the first start the cache is empty: Litfass fetches the posts immediately, answers
`GET /api/posts` with an empty list until that first refresh has finished, and downloads
new media in the background. The page retries every 30 seconds while there are no posts.
On later starts the [snapshot](#snapshot) fills the wall at once.

## Posts shown

The SWAT.io provider reads the configured channels for the last `PROVIDER_SWAT_IO_DAYS`
days and keeps posts that are published and whose publication time has passed. Per post,
the attachments of type video, photo and (LinkedIn) document are used; other attachment
types are ignored.

The page shuffles the posts into random order every time it loads them. A slide shows the
first video of a post if there is one, otherwise its images (at most 20), otherwise only
the text.

## Videos and api.video

With `API_VIDEO_ENABLED`, every SWAT.io refresh lists all videos of the api.video account
(paginated) and matches them to the posts' video URLs by the metadata key `url`, never by
position. A video without a match is uploaded once: api.video pulls the file from the
original URL and encodes it.

Until the MP4 is playable, the post shows the original video. Uploads that are still
encoding are found again on the next refresh, so nothing is uploaded twice. If api.video
fails, the originals are used. Without `API_VIDEO_ENABLED`, videos always use their
original URL and nothing is uploaded.

Cost note: each converted MP4 is delivered by api.video once; with the media proxy
enabled, Litfass downloads it and serves every display from its disk cache.

## PDF carousels

A LinkedIn post with a PDF carousel (SWAT.io attachment category `document`) shows the
pages as a gallery. Litfass downloads the PDF through the media proxy (not from a local or private address)
and renders the pages in pure Rust to JPEG images of 1080 px
width: at most 20 pages, at most 50 MiB per PDF, one render at a time.

The pages are stored under `<MEDIA_PROXY_DIR>/pages/<sha256>/` and served at
`/media/pages/<key>/<n>.jpg`. A document is rendered once and reused on later refreshes;
rendering a first-time PDF takes about 1 to 2 seconds per document in the release build.
This only works with the media proxy enabled; otherwise documents are skipped.

## Media cache

With `MEDIA_PROXY_ENABLED`, URLs of images, profile pictures and videos are rewritten to
`/media/<token>`. URLs on a local or private address pass through unchanged, so the
display loads them directly. Without `MEDIA_PROXY_ENABLED` nothing is cached and PDF
carousels are skipped.

- **No open proxy.** The token only encodes the URL, but the proxy keeps a registry of the
  URLs the current snapshot references (rebuilt on every refresh and when `feed.json` is
  loaded at startup) and only fetches those. Any other token answers `404`, unless the
  file is already in the cache.
- **No local addresses.** For security reasons the proxy never connects to `localhost` or
  to local and private addresses: `0.0.0.0/8`, loopback (`127/8`, `::1`), private
  (`10/8`, `172.16/12`, `192.168/16`), shared (`100.64/10`, used by some clouds for
  metadata), link-local (`169.254/16`, `fe80::/10`), IPv6 unique local (`fc00::/7`) and
  site-local (`fec0::/10`), including IPv4-mapped IPv6 forms. Every other address is
  fetched. IP literals and `*.localhost` names are rejected before the request; host names
  are resolved and their local or private addresses dropped, so a public name pointing at
  a private address fails too. Redirects are followed (at most five)
  only to URLs that pass the same check. This protects cloud metadata endpoints and
  internal services from requests through the proxy.
- **Downloads.** A miss is downloaded once, even if several displays ask at the same time,
  and written atomically (temp file and rename), so a half-downloaded file is never
  served. While a file is downloading, the response is streamed from upstream and the file
  is stored in the background. Upstream cache headers are ignored and the origin sees a
  browser `User-Agent` without forwarding headers. Objects larger than 2 GiB are not
  cached.
- **Prefetch.** After every refresh, new media is downloaded in the background, so the
  first display is instant.
- **Range requests.** Files are served with `Range` support (`206`, `ETag`,
  `Last-Modified`), which `<video>` needs.
- **Immutable URLs.** Every successful `/media` response carries
  `Cache-Control: public, max-age=31536000, immutable`: a URL never changes its content
  (api.video MP4 per video id, unique S3 paths, signed CDN URLs). Errors carry `no-store`.
- **Expiry.** `MEDIA_PROXY_MAX_AGE` is the number of days an item may be absent from the
  feed currently shown. At startup and then hourly, the cleanup marks everything the
  current snapshot references as in use and deletes cached files, their metadata and
  rendered PDF page directories that have not been referenced for that many days. Browser
  requests do not count. If a provider is unreachable, the stored snapshot keeps its media
  alive. The cleanup also removes leftovers of interrupted downloads and renders.

To clear the cache by hand, see the [FAQ](../README.md#faq).

## Snapshot

With the media proxy enabled, the current posts are also written to `feed.json` in
`MEDIA_PROXY_DIR` after each refresh. After a restart Litfass loads it, so the wall is
filled even if SWAT.io is down at startup. The first successful refresh replaces it.
Without the media proxy there is no snapshot, and the wall stays empty until the first
refresh succeeds.

## Frontend

The page is rendered by the server and fetches `/api/posts` from the same origin.

- Slides rotate every 10 seconds; videos are muted and play to the end.
- A video is skipped when it fails, when it stalls for 15 seconds, or when it runs longer
  than its duration plus 15 seconds (5 minutes if the duration is unknown).
- A post with several images is a gallery: 5 seconds per image, the slide lasts
  `max(10 s, images x 5 s)`, a counter such as `3 / 7` is shown, and the images only load
  for the current and the next slide. Broken images are dropped; without any image a slide
  shows only text.
- After `FRONTEND_REFRESH_SECS` the page reloads at the next slide change and picks up new
  posts and new deployments.
- The font (DM Sans) is loaded from Bunny Fonts.

## Health check

`GET /_health` answers `200 OK` on any hostname. It checks that the process serves
requests, not the upstream services. The Docker image's `HEALTHCHECK` runs
`litfass healthcheck`, a subcommand that requests `/_health` on `localhost:$PORT`, because
the image contains no `curl`.

## Logging

Logs go to stdout; `LOG_LEVEL=info` covers startup, refreshes and warnings, `debug` adds
details. Client IPs and user agents are not logged, and the tokens never are, not even in
debug output.

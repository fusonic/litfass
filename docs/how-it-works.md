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
pages as a gallery. Litfass downloads the PDF through the media proxy (its host must be in
`MEDIA_PROXY_ALLOWED_HOSTS`) and renders the pages in pure Rust to JPEG images of 1080 px
width: at most 20 pages, at most 50 MiB per PDF, one render at a time.

The pages are stored under `<MEDIA_PROXY_DIR>/pages/<sha256>/` and served at
`/media/pages/<key>/<n>.jpg`. A document is rendered once and reused on later refreshes;
rendering a first-time PDF takes about 1 to 2 seconds per document in the release build.
This only works with the media proxy enabled; otherwise documents are skipped.

## Media cache

With `MEDIA_PROXY_ENABLED`, URLs of images, profile pictures and videos on a host in
`MEDIA_PROXY_ALLOWED_HOSTS` are rewritten to `/media/<token>`; other URLs pass through
unchanged, so the display loads them directly from their host. Without
`MEDIA_PROXY_ENABLED` nothing is cached and PDF carousels are skipped.

- **No open proxy.** The token only encodes the URL, and the allowed hosts are checked
  again on every `/media` request, not only when rewriting. Redirects from an origin are
  followed only if the target URL is allowed as well.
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

## Allowed hosts matching

`MEDIA_PROXY_ALLOWED_HOSTS` decides which URLs the media proxy rewrites, fetches and
caches. The per-source hosts and the recommended value are listed in
[Choosing `MEDIA_PROXY_ALLOWED_HOSTS`](../README.md#choosing-media_proxy_allowed_hosts).

Rules:

- An entry is a host name, or `*.domain`. The `*` is only allowed as the whole leftmost
  label; `*.domain` allows every subdomain of `domain`, but not `domain` itself.
- An optional `:port` allows exactly that port. Without a port, only the scheme's default
  port (443 for `https`, 80 for `http`) is allowed.
- Only `http` and `https` URLs match, and URLs with user info (`user:pass@host`) never do.
- Host names are compared case-insensitively. Scheme, path and query are not part of an
  entry.

| Entry | Matches | Does not match |
| --- | --- | --- |
| `media.licdn.com` | `https://media.licdn.com/dms/image/abc.jpg?e=1` | `https://media.licdn.com.example.org/x`, `https://cdn.media.licdn.com/x`, `https://media.licdn.com:8443/x` |
| `*.fbcdn.net` | `https://scontent-vie1-1.xx.fbcdn.net/v/t51/x.jpg?oh=1` | `https://fbcdn.net/x` (no subdomain), `https://evil.example/.fbcdn.net/x`, `ftp://scontent.fbcdn.net/x` |
| `cdn.example.org:8443` | `https://cdn.example.org:8443/x` | `https://cdn.example.org/x` (other port) |

If media from another host is not cached (see the [FAQ](../README.md#faq)), add its host
as another entry.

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

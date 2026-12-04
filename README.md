<p align="center">
  <img src="docs/logo-light.svg#gh-light-mode-only" alt="Litfass" width="440">
  <img src="docs/logo-dark.svg#gh-dark-mode-only" alt="Litfass" width="440">
</p>

<p align="center"><strong>Self-hosted social media wall for kiosk displays, built with Rust.</strong><br>
One static binary: slideshow, post fetching, video conversion and media cache.</p>

<p align="center">
  <a href="https://github.com/fusonic/litfass/releases/latest"><img src="https://img.shields.io/github/v/release/fusonic/litfass?sort=semver&label=release" alt="Latest release"></a>
  <a href="https://github.com/fusonic/litfass/pkgs/container/litfass"><img src="https://img.shields.io/badge/ghcr.io-fusonic%2Flitfass-blue?logo=docker&logoColor=white" alt="Container image"></a>
  <a href="https://github.com/fusonic/litfass/actions/workflows/ci.yml"><img src="https://github.com/fusonic/litfass/actions/workflows/ci.yml/badge.svg?branch=main" alt="Pipeline"></a>
  <a href="https://github.com/fusonic/litfass/actions/workflows/test.yml"><img src="https://github.com/fusonic/litfass/actions/workflows/test.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="https://github.com/fusonic/litfass/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/mockup.png" alt="Litfass on a display: a LinkedIn carousel post with its text on the left and the first of four slides on the right" width="960">
</p>

Litfass shows your company's social media posts as a full-screen slideshow on kiosk
displays in the office, the lobby or the canteen.

It fetches the posts from content providers in the background, converts videos
through api.video, and caches all images, videos and PDF carousel pages on disk.
The displays keep running when an upstream service is not reachable. Litfass runs as
one static binary in a minimal Docker image; the page, the API and the media
cache are served by the same process on one origin. There is no database, and no
IP addresses or user agents are logged.

Supported backends today:

- **Content:** [SWAT.io](https://swat.io) (Instagram, LinkedIn, Facebook, ...).
- **Video transcoding:** [api.video](https://api.video), optional.

Content providers are pluggable, so more backends can be added later.

## Features

- Full-screen slideshow of posts with profile picture, name, relative date (German),
  text truncated to 300 characters and the post's media.
- Videos play to the end; slides without video rotate after 10 seconds.
- Posts with several images (Instagram carousels, LinkedIn PDF carousels) are shown as a
  gallery inside the slide with a counter.
- Posts are fetched in the background and kept in memory; if SWAT.io is down, the last
  good result stays on screen, also across restarts.
- Optional video conversion with api.video; the original upload is shown until the MP4 is
  ready, and nothing is uploaded twice.
- Optional media proxy with a disk cache: host allow-list, request coalescing, `Range`
  support for video, immutable browser caching and expiry of media that left the feed.
- LinkedIn PDF carousels are rendered to JPEG pages in pure Rust, once, and then served
  from the cache.
- Configurable refresh interval and background colour; the page reloads itself at a
  slide change, so videos are never cut off.
- One static binary, `FROM scratch` image, non-root user, multi-arch (amd64, arm64).

## Installation

Litfass speaks plain HTTP on port 8080 (change it with `PORT`). It does not handle TLS:
put a reverse proxy or CDN in front of it to serve HTTPS, so that the page, the API
and the media share one HTTPS origin.

```sh
docker run -p 8080:8080 \
  -v litfass-media:/tmp/media \
  -e PROVIDER_SWAT_IO_ENABLED=true \
  -e PROVIDER_SWAT_IO_TOKEN=<swat-token> \
  -e PROVIDER_SWAT_IO_WORKSPACE_ID=<workspace-id> \
  -e PROVIDER_SWAT_IO_CHANNEL_IDS=<channel-id>,<channel-id> \
  -e API_VIDEO_ENABLED=true \
  -e API_VIDEO_TOKEN=<api-video-token> \
  -e MEDIA_PROXY_ENABLED=true \
  -e 'MEDIA_PROXY_ALLOWED_HOSTS=vod.api.video,posts-swat-io.s3.eu-central-1.amazonaws.com,*.fbcdn.net,media.licdn.com' \
  ghcr.io/fusonic/litfass:latest
```

Open <http://localhost:8080>. The volume keeps the media cache and the snapshot
across restarts. Without a mounted volume Litfass still works (the image ships a writable
`/tmp/media`), but the cache is lost when the container is removed.

On the first start the cache is empty: Litfass fetches the posts immediately, answers
`GET /api/posts` with an empty list until that first refresh has finished, and downloads
new media in the background. The page retries every 30 seconds while there are no
posts. On later starts the stored snapshot fills the wall at once (see
[Snapshot](#how-it-behaves)).

## Configuration

All settings are environment variables. Boolean values accept `true`/`false`,
`1`/`0`, `yes`/`no` and `on`/`off` (case-insensitive). Empty values count as unset.

### General

| Name | Description | Default |
| --- | --- | --- |
| `PORT` | Port Litfass listens on (1 to 65535), on all interfaces. | `8080` |
| `LOG_LEVEL` | `error`, `warn`, `info`, `debug` or `trace`. Client IPs and tokens are never logged. | `info` |

### Frontend

| Name | Description | Default |
| --- | --- | --- |
| `FRONTEND_REFRESH_SECS` | Interval of the full page reload in seconds, at least `60`. The reload waits for the next slide change. | `3600` |
| `FRONTEND_BACKGROUND_COLOR` | Page background as hex colour, `#rgb` or `#rrggbb`. | `#f0f0f0` |

### SWAT.io provider

| Name | Description | Default |
| --- | --- | --- |
| `PROVIDER_SWAT_IO_ENABLED` | Enable the SWAT.io provider. At least one provider must be enabled, and SWAT.io is the only one today, so this is effectively required. | `false` |
| `PROVIDER_SWAT_IO_TOKEN` | SWAT.io API token. | required if enabled |
| `PROVIDER_SWAT_IO_WORKSPACE_ID` | SWAT.io workspace id (number), for example `<workspace-id>`. See below. | required if enabled |
| `PROVIDER_SWAT_IO_CHANNEL_IDS` | Comma-separated channel ids (numbers) to show, for example `<channel-id>,<channel-id>`; at least one. See below. | required if enabled |
| `PROVIDER_SWAT_IO_DAYS` | Look-back window in days, `1` to `365`. | `30` |
| `PROVIDER_SWAT_IO_REFRESH_SECS` | How often SWAT.io is queried, in seconds, at least `10`. | `600` |

Workspace and channel ids are plain numbers. Take them from your SWAT.io account (the
workspace and the channels you want to show) or from the SWAT.io API, which lists your
workspaces and channels. Use placeholders such as `<workspace-id>` and `<channel-id>` in
shared notes and keep the real values in `.env.local` or your secrets. Only posts from the
listed channels are shown.

### api.video

| Name | Description | Default |
| --- | --- | --- |
| `API_VIDEO_ENABLED` | Convert videos with api.video. Without it, videos use their original URL. | `false` |
| `API_VIDEO_TOKEN` | The api.video API key (the token is that key, from the api.video dashboard under API keys). | required if enabled |

### Media proxy

| Name | Description | Default |
| --- | --- | --- |
| `MEDIA_PROXY_ENABLED` | Serve images, videos and rendered PDF pages through Litfass's disk cache. Without it, URLs are passed through unchanged, `/media` answers `404`, PDF documents are skipped and no snapshot is written. | `false` |
| `MEDIA_PROXY_ALLOWED_HOSTS` | Comma-separated allow-list of hosts the proxy may fetch from: `host` or `*.domain` (any subdomain, not the domain itself), optionally with `:port` (without port only the default port matches). No scheme, no path. Only http(s) URLs without userinfo match. | required if the proxy is enabled; **no default** (see [below](#choosing-media_proxy_allowed_hosts)) |
| `MEDIA_PROXY_MAX_AGE` | Days an item may be absent from the shown feed before it is deleted, at least `1`. | `7` |
| `MEDIA_PROXY_DIR` | Directory of the media cache and the snapshot. Created at startup. | `/tmp/media` |

### Startup validation

Litfass checks the whole configuration before it starts and exits with a message such as
`configuration error: PROVIDER_SWAT_IO_TOKEN is required when PROVIDER_SWAT_IO_ENABLED is true`
if

- a value is invalid (not a number, outside its range, not a hex colour, not a boolean,
  a malformed host entry),
- a required variable is missing, or `MEDIA_PROXY_ALLOWED_HOSTS` contains an entry that
  is not a valid host name (for example with a scheme or path, or a `*` anywhere but as the
  whole leftmost label),
- no content provider is enabled, or
- `MEDIA_PROXY_DIR` cannot be created or written to.

It only logs a warning if `API_VIDEO_ENABLED` is true but `MEDIA_PROXY_ALLOWED_HOSTS` does
not allow `vod.api.video`: converted videos then work, but are not cached.

### Choosing `MEDIA_PROXY_ALLOWED_HOSTS`

`MEDIA_PROXY_ALLOWED_HOSTS` has **no default** and is **required when the media proxy is
enabled** (`MEDIA_PROXY_ENABLED=true`). Litfass only rewrites, fetches and caches URLs whose
host is on this list, so you decide explicitly which origins it may contact. Allow these
hosts for each source:

| Source | Host | Content |
| --- | --- | --- |
| SWAT.io | `posts-swat-io.s3.eu-central-1.amazonaws.com` | Uploaded images, videos and LinkedIn PDF documents |
| SWAT.io | `*.fbcdn.net` | Instagram and Facebook profile pictures and images |
| SWAT.io | `media.licdn.com` | LinkedIn profile pictures and images |
| api.video | `vod.api.video` | Converted MP4 files |

Value for SWAT.io only:

```
posts-swat-io.s3.eu-central-1.amazonaws.com,*.fbcdn.net,media.licdn.com
```

Value for api.video only: `vod.api.video`

Recommended value for SWAT.io and api.video combined:

```
vod.api.video,posts-swat-io.s3.eu-central-1.amazonaws.com,*.fbcdn.net,media.licdn.com
```

Rules:

- An entry is a host name, or `*.domain`. The `*` is only allowed as the whole leftmost
  label; `*.domain` allows every subdomain of `domain`, but not `domain` itself.
- An optional `:port` allows exactly that port. Without a port, only the scheme's default
  port (443 for `https`, 80 for `http`) is allowed.
- Only `http` and `https` URLs match, and URLs with user info (`user:pass@host`) never do.
- Host names are compared case-insensitively. Scheme, path and query are not part of an entry.

| Entry | Matches | Does not match |
| --- | --- | --- |
| `media.licdn.com` | `https://media.licdn.com/dms/image/abc.jpg?e=1` | `https://media.licdn.com.example.org/x`, `https://cdn.media.licdn.com/x`, `https://media.licdn.com:8443/x` |
| `*.fbcdn.net` | `https://scontent-vie1-1.xx.fbcdn.net/v/t51/x.jpg?oh=1` | `https://fbcdn.net/x` (no subdomain), `https://evil.example/.fbcdn.net/x`, `ftp://scontent.fbcdn.net/x` |
| `cdn.example.org:8443` | `https://cdn.example.org:8443/x` | `https://cdn.example.org/x` (other port) |

If media from another host is not cached (see the FAQ), add its host as another entry.

## How it behaves

**Providers and refresh.** Each enabled provider refreshes on its own interval
(`PROVIDER_SWAT_IO_REFRESH_SECS`), starting immediately at startup, and keeps its posts
in memory. `GET /api/posts` answers from memory with a provider-neutral JSON list and
never calls an upstream. If a refresh fails, the last good result is kept and the error
is logged. If a follow-up page of a multi-page SWAT.io result fails, the posts of the
pages already read are used. SWAT.io pagination is followed up to 50 pages.

**Posts shown.** The SWAT.io provider reads the configured channels for the last
`PROVIDER_SWAT_IO_DAYS` days and keeps posts that are published and whose publication
time has passed. Per post, the attachments of type video, photo and (LinkedIn)
document are used; other attachment types are ignored. The page shuffles the posts into
random order every time it loads them. A slide shows the first video of a post if there is
one, otherwise its images (at most 20), otherwise only the text.

**Videos and api.video.** With `API_VIDEO_ENABLED`, every SWAT.io refresh lists all
videos of the api.video account (paginated) and matches them to the posts' video URLs by
the metadata key `url`, never by position. A video without a match is uploaded once:
api.video pulls the file from the original URL and encodes it. Until the MP4 is playable,
the post shows the original video; uploads that are still encoding are found again on the
next refresh, so nothing is uploaded twice. If api.video fails, the originals are used.
Cost note: each converted MP4 is delivered by api.video once; with the media proxy
enabled, Litfass downloads it and serves every display from its disk cache.

**PDF carousels.** A LinkedIn post with a PDF carousel (SWAT.io attachment category
`document`) shows the pages as a gallery. Litfass downloads the PDF through the media proxy
(its host must be in `MEDIA_PROXY_ALLOWED_HOSTS`) and renders the pages in pure Rust to JPEG
images of 1080 px width: at most 20 pages, at most 50 MiB per PDF, one render at a time.
The pages are stored under `<MEDIA_PROXY_DIR>/pages/<sha256>/` and served at
`/media/pages/<key>/<n>.jpg`. A document is rendered once and reused on later refreshes;
rendering a first-time PDF takes about 1 to 2 seconds per document in the release build.
This only works with the media proxy enabled; otherwise documents are skipped.

**Media cache.** With `MEDIA_PROXY_ENABLED`, URLs of images, profile pictures and videos
on a host in `MEDIA_PROXY_ALLOWED_HOSTS` are rewritten to `/media/<token>`; other URLs pass
through unchanged.

- *No open proxy.* The token only encodes the URL, and the allowed hosts are checked again on
  every `/media` request, not only when rewriting. Redirects from an origin are followed
  only if the target URL is allowed as well.
- *Downloads.* A miss is downloaded once, even if several displays ask at the same time,
  and written atomically (temp file and rename), so a half-downloaded file is never
  served. While a file is downloading, the response is streamed from upstream and the file
  is stored in the background. Upstream cache headers are ignored and the origin sees a
  browser `User-Agent` without forwarding headers. Objects larger than 2 GiB are not cached.
- *Prefetch.* After every refresh, new media is downloaded in the background, so the first
  display is instant.
- *Range requests.* Files are served with `Range` support (`206`, `ETag`,
  `Last-Modified`), which `<video>` needs.
- *Immutable URLs.* Every successful `/media` response carries
  `Cache-Control: public, max-age=31536000, immutable`: a URL never changes its content
  (api.video MP4 per video id, unique S3 paths, signed CDN URLs). Errors carry `no-store`.
- *Expiry.* `MEDIA_PROXY_MAX_AGE` is the number of days an item may be absent from the feed
  currently shown. At startup and then hourly, the cleanup marks everything the current
  snapshot references as in use and deletes cached files, their metadata and rendered PDF
  page directories that have not been referenced for that many days. Browser requests do not
  count. If a provider is unreachable, the stored snapshot keeps its media alive. The cleanup
  also removes leftovers of interrupted downloads and renders.

**Snapshot.** With the media proxy enabled, the current posts are also written to
`feed.json` in `MEDIA_PROXY_DIR` after each refresh. After a restart Litfass loads it, so
the wall is filled even if SWAT.io is down at startup. The first successful refresh
replaces it. Without the media proxy there is no snapshot, and the wall stays empty
until the first refresh succeeds.

**Frontend.** The page is rendered by the server and fetches `/api/posts` from the same
origin. Slides rotate every 10 seconds; videos are muted and play to the end. A video is
skipped when it fails, when it stalls for 15 seconds, or when it runs longer than its
duration plus 15 seconds (5 minutes if the duration is unknown). A post with several
images is a gallery: 5 seconds per image, the slide lasts `max(10 s, images x 5 s)`, a
counter such as `3 / 7` is shown, and the images only load for the current and the next
slide. Broken images are dropped; without any image a slide shows only text. After
`FRONTEND_REFRESH_SECS` the page reloads at the next slide change and picks up new
posts and new deployments. The font (DM Sans) is loaded from Bunny Fonts.

**Health check.** `GET /_health` answers `200 OK` on any hostname. It checks that the
process serves requests, not the upstream services. The Docker image's `HEALTHCHECK`
runs `litfass healthcheck`, a subcommand that requests `/_health` on `localhost:$PORT`,
because the image contains no `curl`.

**Logging.** Logs go to stdout; `LOG_LEVEL=info` covers startup, refreshes and warnings,
`debug` adds details. Client IPs and user agents are not logged, and the tokens never are,
not even in debug output.

## Running on Kubernetes

Litfass ships no Kubernetes configuration. What the deployment needs:

- **One replica.** The posts live in the memory of the pod and the media cache is a local
  directory. More replicas work, but each fetches, uploads and caches on its own: every
  replica queries SWAT.io and downloads every file, so they are not recommended.
- **A persistent volume** mounted at `MEDIA_PROXY_DIR`, so the cache and `feed.json` survive
  restarts and re-scheduling. Sizing: a month of posts is roughly 6 videos of about 65 MB
  plus images, so a few hundred MB; allow a few GB if you extend the look-back window or
  have many video posts.
- **Probes** for liveness and readiness on `GET /_health` on port 8080.
- **Security context:** the image runs as the non-root user `10001` and works with a
  read-only root filesystem; the only path it writes to is `MEDIA_PROXY_DIR`. Make the
  volume writable for that user.
- **Secrets:** pass `PROVIDER_SWAT_IO_TOKEN` and `API_VIDEO_TOKEN` from secrets, not as plain
  values.
- **TLS in front** of the service (ingress or load balancer). Litfass itself speaks only HTTP.
- **Graceful shutdown:** Litfass stops on `SIGTERM` (and Ctrl+C), finishes open requests and
  exits; the default termination grace period is enough. Files are written atomically, so an
  abrupt kill does not corrupt the cache.

## Architecture

```mermaid
flowchart LR
    kiosk["Kiosk browser"] -- "/, /api/posts, /media" --> litfass["Litfass"]
    litfass -- "GraphQL: posts" --> swat["SWAT.io"]
    litfass -- "list and upload videos" --> apivideo["api.video API"]
    litfass -- "fetch media and PDFs (allowed hosts)" --> origins["Media origins (vod.api.video, SWAT.io S3, fbcdn, licdn)"]
    litfass --- disk[("MEDIA_PROXY_DIR")]
```

Request flow:

1. A provider loop queries SWAT.io, the transcoder matches or uploads videos at api.video,
   media URLs that are on an allowed host are rewritten to `/media/...`, and the result replaces
   the in-memory snapshot (and `feed.json`). New media is prefetched into the disk cache.
2. The kiosk browser loads `/`, fetches `/api/posts` (answered from memory) and requests
   images, videos and PDF pages from `/media/...`.
3. `/media` serves from the disk cache. On a miss, Litfass checks the allowed hosts, fetches the
   file from its origin and streams it to the browser while storing it.

## Kiosk setup

Run the page in an Edge kiosk, with remote debugging for inspection:

```
start msedge https://<your litfass host> --kiosk --edge-kiosk-type=public-browsing --remote-debugging-port=9222 --user-data-dir="C:\temp\kiosk_debug"
```

To inspect it remotely:

- Open a normal Edge or Chrome window.
- Type `edge://inspect` (or `chrome://inspect`) in the address bar.
- Click "Configure..." and make sure `localhost:9222` is in the list.
- Look under the "Remote Target" section. The kiosk page is listed there with an "inspect" link.

## Development

Configuration works like in Symfony: [`.env`](.env) is committed and holds the
development defaults (port 3000, `LOG_LEVEL=debug`, media proxy enabled with its cache in
`target/media`, empty tokens). It never contains secrets. `.env.local` is ignored by
git, is loaded after `.env` and overrides it: put your tokens, workspace and channel ids
there.

```sh
echo 'PROVIDER_SWAT_IO_TOKEN=<swat-token>' >> .env.local
make run    # run natively on http://localhost:3000
make test   # run all tests
make lint   # cargo fmt --check and clippy, like CI
make fmt    # format the code
make help   # list all targets
```

The tests mock all upstreams (SWAT.io, api.video, media origins) with in-process HTTP
servers, so they need neither tokens nor network access. See
[CONTRIBUTING.md](CONTRIBUTING.md) for requirements, conventions and releases.

## FAQ

### Why does Litfass replace the n8n flow and Squid?

The previous setup was a static page, an n8n webhook that queried SWAT.io and api.video on
every page load, and a Squid caching proxy for api.video videos. That meant a call to both
upstreams per reload, a blank wall when n8n or SWAT.io was down, only the newest 100
api.video videos considered (older ones were uploaded again), no pagination, and a
cache that only covered one host and no access control. Litfass does all three jobs in one
process: background refresh, paginated lookups, one upload per video, a host-restricted cache
for all media and a snapshot that survives restarts.

### Why are some images or videos not cached?

Only URLs whose host is in `MEDIA_PROXY_ALLOWED_HOSTS` are cached. A media URL from another host
is passed to the browser unchanged, so the display loads it directly from that host. Find
the host in the browser's network inspector (see [Kiosk setup](#kiosk-setup)) and add it
to `MEDIA_PROXY_ALLOWED_HOSTS`. Litfass also logs a warning at startup if api.video is enabled but its host
is not covered. Without `MEDIA_PROXY_ENABLED` nothing is cached, and PDF carousels are
skipped.

### Why does a video show the original quality first?

A new video is not available from api.video immediately: it is uploaded on the first
refresh that sees it and encoded afterwards. Until the MP4 is playable, the post uses the
original file. A later refresh (every `PROVIDER_SWAT_IO_REFRESH_SECS`) switches the post
to the MP4, and the display picks it up with its next page reload.

### What happens when api.video is disabled?

Videos always use their original URL, nothing is uploaded and no api.video account is
needed. With the media proxy enabled the original files are still cached, if their host
is allowed.

### How do I clear the cache?

Stop Litfass, delete the contents of `MEDIA_PROXY_DIR` (or the volume) and start it again.
Everything is downloaded or rendered again on the next refresh. To only drop the stored
posts, delete `feed.json` in that directory. Without manual action, files that are no
longer in the feed expire after `MEDIA_PROXY_MAX_AGE` days (default 7).

## License

[MIT](LICENSE)

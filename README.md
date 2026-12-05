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

Litfass shows social media posts as a full-screen slideshow on kiosk displays. It fetches
posts in the background, converts videos and caches media on disk, so displays keep
running when an upstream service is down.

Backends: [SWAT.io](https://swat.io) (Instagram, LinkedIn, Facebook, ...) for content,
optionally [api.video](https://api.video) for video transcoding.

## Features

- Slides with profile picture, name, relative date (German), text (max. 300 characters) and media.
- Videos play to the end; other slides rotate after 10 seconds.
- Multi-image posts (Instagram carousels, LinkedIn PDF carousels) become galleries.
- Keeps showing the last good result if SWAT.io is down, also across restarts.
- Optional api.video conversion; nothing is uploaded twice.
- Optional media proxy with disk cache, `Range` support and expiry.
- No database; no IP addresses or user agents logged.
- `FROM scratch` image, non-root, amd64 and arm64.

## Installation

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
  ghcr.io/fusonic/litfass:latest
```

Open <http://localhost:8080>. The volume keeps the media cache and the snapshot across
restarts. On the first start the wall is empty until the first refresh finishes.

Litfass serves plain HTTP. For HTTPS, put a reverse proxy or CDN in front.

## Configuration

Environment variables. Booleans accept `true`/`false`, `1`/`0`, `yes`/`no`, `on`/`off`
(case-insensitive). Empty values count as unset. Invalid configuration, a missing required
variable, no enabled provider or an unwritable `MEDIA_PROXY_DIR` stop Litfass at startup
with an error message.

### General

| Name | Description | Default |
| --- | --- | --- |
| `PORT` | Listen port (1–65535), all interfaces. | `8080` |
| `LOG_LEVEL` | `error`, `warn`, `info`, `debug` or `trace`. | `info` |

### Frontend

| Name | Description | Default |
| --- | --- | --- |
| `FRONTEND_REFRESH_SECS` | Page reload interval in seconds (min. `60`); waits for the next slide change. | `3600` |
| `FRONTEND_BACKGROUND_COLOR` | Background, `#rgb` or `#rrggbb`. | `#f0f0f0` |

### SWAT.io

| Name | Description | Default |
| --- | --- | --- |
| `PROVIDER_SWAT_IO_ENABLED` | Enable SWAT.io. Currently the only provider, so effectively required. | `false` |
| `PROVIDER_SWAT_IO_TOKEN` | API token. | required if enabled |
| `PROVIDER_SWAT_IO_WORKSPACE_ID` | Workspace id (number). | required if enabled |
| `PROVIDER_SWAT_IO_CHANNEL_IDS` | Comma-separated channel ids (numbers) to show. | required if enabled |
| `PROVIDER_SWAT_IO_DAYS` | Look-back window in days (1–365). | `30` |
| `PROVIDER_SWAT_IO_REFRESH_SECS` | Refresh interval in seconds (min. `10`). | `600` |

### api.video

| Name | Description | Default |
| --- | --- | --- |
| `API_VIDEO_ENABLED` | Convert videos; otherwise the original URL is used. | `false` |
| `API_VIDEO_TOKEN` | API key. | required if enabled |

### Media proxy

| Name | Description | Default |
| --- | --- | --- |
| `MEDIA_PROXY_ENABLED` | Serve media through the disk cache. Without it, URLs are not rewritten, PDF carousels are skipped and no snapshot is written. | `false` |
| `MEDIA_PROXY_MAX_AGE` | Days an item may be absent from the feed before deletion (min. `1`). | `7` |
| `MEDIA_PROXY_DIR` | Cache and snapshot directory. | `/tmp/media` |

The proxy only fetches URLs from the current feed and never connects to local or private
addresses; media on such addresses is loaded by the display directly. Details:
[Media cache](docs/how-it-works.md#media-cache).

`MEDIA_PROXY_ALLOWED_HOSTS` is obsolete and ignored with a warning.

## Documentation

- [How it works](docs/how-it-works.md): runtime behaviour.
- [Architecture](docs/architecture.md): components and modules.
- [Contributing](CONTRIBUTING.md): development, tests, releases.

## FAQ

### Why are some media not cached?

Media on local or private addresses is never proxied. Failed downloads are logged as
warnings and answer `502`.

### Why does a video show in original quality first?

New videos are encoded by api.video after upload. Until the MP4 is ready, the original is
shown; the display switches with its next page reload.

### How do I clear the cache?

Stop Litfass, empty `MEDIA_PROXY_DIR` and restart. To only drop the stored posts, delete
`feed.json`. Unused files expire automatically after `MEDIA_PROXY_MAX_AGE` days.

## License

[MIT](LICENSE)

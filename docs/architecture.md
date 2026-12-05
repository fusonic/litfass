# Architecture

[Back to the README](../README.md)

Litfass is one process: it fetches posts in the background, keeps them in memory and
serves the page, the API and the media cache on one origin. For the runtime behaviour in
detail see [How it works](how-it-works.md).

## Overview

```mermaid
flowchart LR
    kiosk["Kiosk browser"] -- "/, /api/posts, /media" --> litfass["Litfass"]
    litfass -- "GraphQL: posts" --> swat["SWAT.io"]
    litfass -- "list and upload videos" --> apivideo["api.video API"]
    litfass -- "fetch media and PDFs (no local or private addresses)" --> origins["Media origins (vod.api.video, SWAT.io S3, fbcdn, licdn)"]
    litfass --- disk[("MEDIA_PROXY_DIR")]
```

## Request flow

1. A provider loop queries SWAT.io, the transcoder matches or uploads videos at api.video,
   media URLs are rewritten to `/media/...` and registered with the media store, and the
   result replaces the in-memory snapshot (and `feed.json`). New media is prefetched into
   the disk cache.
2. The kiosk browser loads `/`, fetches `/api/posts` (answered from memory) and requests
   images, videos and PDF pages from `/media/...`.
3. `/media` serves from the disk cache. On a miss, Litfass checks that the current snapshot
   references the URL, fetches the file from its origin (no local or private addresses) and
   streams it to the browser while storing it.

## Modules

The binary in `src/main.rs` only wires the configuration and the HTTP server together;
everything else is a library (`src/lib.rs`) so the tests in `tests/` can use it directly.

| Module | Purpose |
| --- | --- |
| `src/config.rs` | Reads and validates the configuration from environment variables. |
| `src/model.rs` | Provider-neutral post model, as served by `GET /api/posts`. |
| `src/feed.rs` | Refresh pipeline: fetch, transcode, rewrite media URLs, publish the snapshot and persist `feed.json`. |
| `src/providers/` | Content providers, the sources of posts; `swat.rs` is the SWAT.io GraphQL provider. |
| `src/transcode/` | Video transcoding services; `api_video.rs` matches, uploads and resolves videos at api.video. |
| `src/documents.rs` | Renders PDF documents (LinkedIn carousels) to one JPEG per page. |
| `src/media/mod.rs` | Media proxy: tokens, URL rewriting and the keys the snapshot references. |
| `src/media/guard.rs` | Keeps the proxy away from local and private addresses (URL check, DNS filter, redirect policy). |
| `src/media/store.rs` | Disk store for proxied media: registry of served URLs, downloads, atomic writes, `Range` serving. |
| `src/media/janitor.rs` | Deletes expired cache entries and leftover temp files. |
| `src/web/` | HTTP layer: router, shared state and the handlers for the page, `/api/posts`, `/media` and `/_health`. |
| `src/assets.rs` | Static assets embedded in the binary, served under content-hashed names. |

The page is an Askama template in `templates/`; the stylesheet, script and images are in
`assets/`.

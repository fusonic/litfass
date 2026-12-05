# Architecture

[Back to the README](../README.md)

```mermaid
flowchart LR
    kiosk["Kiosk browser"] -- "/, /api/posts, /media" --> litfass["Litfass"]
    litfass -- "GraphQL: posts" --> swat["SWAT.io"]
    litfass -- "list and upload videos" --> apivideo["api.video API"]
    litfass -- "fetch media and PDFs (no local or private addresses)" --> origins["Media origins (vod.api.video, SWAT.io S3, fbcdn, licdn)"]
    litfass --- disk[("MEDIA_PROXY_DIR")]
```

## Request flow

1. A provider loop queries SWAT.io, the transcoder resolves videos at api.video, media URLs
   are rewritten to `/media/...` and registered, and the result replaces the in-memory
   snapshot and `feed.json`. New media is prefetched.
2. The browser loads `/`, then `/api/posts` (from memory) and `/media/...`.
3. `/media` serves from disk. On a miss it checks the URL is registered, fetches it and
   streams it while storing it.

## Modules

`src/main.rs` only wires configuration and server; everything else is in the library
(`src/lib.rs`) so tests can use it.

| Module | Purpose |
| --- | --- |
| `src/config.rs` | Configuration from environment variables. |
| `src/model.rs` | Provider-neutral post model served by `/api/posts`. |
| `src/feed.rs` | Refresh pipeline: fetch, transcode, rewrite URLs, publish and persist. |
| `src/providers/` | Content providers; `swat.rs` is SWAT.io. |
| `src/transcode/` | Video transcoding; `api_video.rs` is api.video. |
| `src/documents.rs` | PDF to JPEG rendering. |
| `src/media/mod.rs` | Media tokens and URL rewriting. |
| `src/media/guard.rs` | Blocks local and private addresses (URL check, DNS filter, redirects). |
| `src/media/store.rs` | Disk store: URL registry, downloads, atomic writes, `Range`. |
| `src/media/janitor.rs` | Expiry and temp file cleanup. |
| `src/web/` | Router and handlers for `/`, `/api/posts`, `/media`, `/_health`. |
| `src/assets.rs` | Embedded static assets with content-hashed names. |

# Running on Kubernetes

[Back to the README](../README.md)

Litfass ships no Kubernetes configuration. What the deployment needs:

- **One replica.** The posts live in the memory of the pod and the media cache is a local
  directory. More replicas work, but each fetches, uploads and caches on its own: every
  replica queries SWAT.io and downloads every file, so they are not recommended.
- **A persistent volume** mounted at `MEDIA_PROXY_DIR`, so the cache and `feed.json`
  survive restarts and re-scheduling. Sizing: a month of posts is roughly 6 videos of
  about 65 MB plus images, so a few hundred MB; allow a few GB if you extend the look-back
  window or have many video posts.
- **Probes** for liveness and readiness on `GET /_health` on port 8080.
- **Security context:** the image runs as the non-root user `10001` and works with a
  read-only root filesystem; the only path it writes to is `MEDIA_PROXY_DIR`. Make the
  volume writable for that user.
- **Secrets:** pass `PROVIDER_SWAT_IO_TOKEN` and `API_VIDEO_TOKEN` from secrets, not as
  plain values.
- **TLS in front** of the service (ingress or load balancer). Litfass itself speaks only
  HTTP.
- **Graceful shutdown:** Litfass stops on `SIGTERM` (and Ctrl+C), finishes open requests
  and exits; the default termination grace period is enough. Files are written
  atomically, so an abrupt kill does not corrupt the cache.

See [How it works](how-it-works.md#media-cache) for what is stored in the media directory.

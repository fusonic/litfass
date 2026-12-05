# Contributing

## Requirements

- Rust 1.99+ with `rustfmt` and `clippy`, and `make`.
- Docker, only to build the image.

## Run locally

```sh
echo 'PROVIDER_SWAT_IO_TOKEN=<your SWAT.io token>' >> .env.local
make run
```

Open <http://localhost:3000>. [`.env`](.env) holds the committed development defaults
without secrets. `.env.local` is git-ignored and overrides it: put tokens and ids there
(e.g. `API_VIDEO_ENABLED=true` and `API_VIDEO_TOKEN` to test transcoding). There is no file
watcher; restart `make run` after changes.

| Command | What it does |
| --- | --- |
| `make run` | Run on port 3000 |
| `make test` | Run all tests |
| `make lint` | Check formatting and run clippy, like CI |
| `make fmt` | Format the code |
| `make help` | List all targets |

Tests live in [`tests/`](tests) and mock all upstreams; no tokens or network needed.

The page is an [Askama](https://github.com/askama-rs/askama) template in
[`templates/`](templates); stylesheet, script and images are in [`assets/`](assets).
Everything is embedded in the binary; there is no frontend build step.

## Pull requests

Run `make lint` and `make test`, and:

- Document every environment variable in the [README](README.md#configuration).
- Update [`docs/`](docs) when documented behaviour changes.
- Justify new dependencies in the pull request.

## Releasing

```sh
git tag v1.2.0 && git push origin v1.2.0
```

The release workflow tests, builds an amd64/arm64 image, pushes it to
`ghcr.io/fusonic/litfass` as `1.2.0`, `1.2` and `latest`, and creates a GitHub Release.
Pre-release tags such as `v1.3.0-rc1` only get their own tag.

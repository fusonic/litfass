# Contributing to Litfass

Thanks for helping. This guide gets Litfass running locally and explains the
conventions the CI checks.

## Requirements

- Rust 1.99 or newer (`rustup`, with `rustfmt` and `clippy`) and `make`.
- Docker, only if you want to build the container image.

## Run locally

```sh
echo 'PROVIDER_SWAT_IO_TOKEN=<your SWAT.io token>' >> .env.local
make run
```

Open <http://localhost:3000>. Configuration works like in Symfony: [`.env`](.env) is
committed and holds the development defaults with empty tokens (port 3000,
`LOG_LEVEL=debug`, the media proxy enabled with its cache in `target/media`, the SWAT.io
channels). `.env.local` is ignored by git, is loaded after `.env` and overrides it: put your tokens, workspace and
channel ids there, and e.g. `API_VIDEO_ENABLED=true` with `API_VIDEO_TOKEN` to test the api.video transcoding.
Never put secrets into `.env`. For the code layout see
[Architecture](docs/architecture.md). There is no file watcher: stop it with Ctrl+C and run
`make run` again after a change.

| Command | What it does |
| --- | --- |
| `make run` | Run Litfass natively on port 3000 |
| `make test` | Run all tests |
| `make lint` | Check formatting and run clippy like CI does |
| `make fmt` | Format the code |
| `make help` | List all targets |

## Tests

```sh
make test
```

All tests live in [`tests/`](tests). The upstreams (SWAT.io, api.video, media
origins) are mocked with in-process HTTP servers, so no real tokens or network
access are needed.

## Styles and templates

The page is an [Askama](https://github.com/askama-rs/askama) template in
[`templates/`](templates); the stylesheet, script and images in
[`assets/`](assets). Everything is compiled into the binary and served under
content-hashed names, so there is no build step and no Node.

## Before you open a pull request

```sh
make lint
make test
```

- Every environment variable the code reads must be documented in the
  [README](README.md#configuration).
- Update the pages in [`docs/`](docs) if you change documented behaviour.
- Keep dependencies few. New crates need a reason in the pull request.

## Releasing

Maintainers push a tag:

```sh
git tag v1.2.0 && git push origin v1.2.0
```

The release workflow runs all tests, builds a multi-arch image (amd64, arm64),
pushes it to the GitHub Container Registry (`ghcr.io/fusonic/litfass`) as `1.2.0`,
`1.2` and `latest` and creates a GitHub Release with generated notes.
Pre-release tags such as `v1.3.0-rc1` only get their own tag.

No extra secrets are needed: the workflow pushes with the built-in `GITHUB_TOKEN`.
After the first release, set the package's visibility to public in the repository's
package settings.

# syntax=docker/dockerfile:1

ARG RUST_VERSION=1.100
# The rust image is not published for the newest Alpine yet, so the build stage
# trails the runtime helper stages.
ARG RUST_ALPINE_VERSION=3.24
ARG ALPINE_VERSION=3.25

# 1. Build a static musl binary.
FROM rust:${RUST_VERSION}-alpine${RUST_ALPINE_VERSION} AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates
COPY assets ./assets
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
 && cp target/release/litfass /litfass

# 2. CA certificates and an empty media directory owned by the runtime user, so
# the default MEDIA_PROXY_DIR works without a mounted volume.
FROM alpine:${ALPINE_VERSION} AS rootfs
RUN apk add --no-cache ca-certificates \
 && mkdir -p /rootfs/tmp/media \
 && chown 10001:10001 /rootfs/tmp/media

# 3. Minimal runtime: the binary and CA certificates, nothing else.
FROM scratch
COPY --from=rootfs /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=rootfs --chown=10001:10001 /rootfs/tmp/media /tmp/media
COPY --from=build /litfass /litfass
USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 CMD ["/litfass", "healthcheck"]
ENTRYPOINT ["/litfass"]

# syntax=docker/dockerfile:1.7

FROM rust:1-bookworm AS builder

WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY assets ./assets

RUN cargo build --release --locked --bin midas-server \
    && strip /src/target/release/midas-server

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates gosu \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 appuser \
    && useradd --uid 1000 --gid 1000 --home-dir /data --shell /usr/sbin/nologin appuser \
    && mkdir -p /data/backups /data/attachments \
    && chown -R appuser:appuser /data

ENV HOST=0.0.0.0 \
    PORT=8000 \
    DB_PATH=/data/finance.db \
    BACKUPS_DIR=/data/backups \
    ATTACHMENTS_DIR=/data/attachments \
    RUST_LOG=info

COPY --from=builder /src/target/release/midas-server /usr/local/bin/midas-server
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod 0755 /usr/local/bin/docker-entrypoint.sh /usr/local/bin/midas-server

VOLUME ["/data"]
EXPOSE 8000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/midas-server", "--healthcheck"]

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["/usr/local/bin/midas-server"]

# syntax=docker/dockerfile:1
FROM node:24-slim AS web
WORKDIR /web
RUN npm install -g pnpm@10
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web .
RUN pnpm build

FROM rust:1-bookworm AS rust
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && \
    cp target/release/api target/release/collector target/release/enricher target/release/phone /usr/local/bin/

FROM debian:bookworm-slim AS base
RUN useradd --create-home feed && install -d -o feed -m 700 /data
USER feed

FROM base AS collector
COPY --from=rust /usr/local/bin/collector /usr/local/bin/
ENV SESSION_PATH=/data/telegram.session
ENTRYPOINT ["collector"]
CMD ["run"]

FROM debian:bookworm-slim AS certs
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates

FROM base AS enricher
COPY --from=certs /etc/ssl/certs /etc/ssl/certs
COPY --from=rust /usr/local/bin/enricher /usr/local/bin/
CMD ["enricher"]

FROM base AS phone
COPY --from=certs /etc/ssl/certs /etc/ssl/certs
COPY --from=rust /usr/local/bin/phone /usr/local/bin/
ENTRYPOINT ["phone"]
CMD ["run"]

FROM base AS api
COPY --from=rust /usr/local/bin/api /usr/local/bin/
COPY --from=web /web/dist /web
ENV WEB_DIR=/web BIND=0.0.0.0:8080
CMD ["api"]

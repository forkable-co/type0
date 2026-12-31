# type0 — build a self-contained server image.
# Multi-stage: build the React dashboard, then compile the server (which embeds
# web/dist + the widget/status assets), and ship a slim runtime with just the
# single binary — nothing else is copied at runtime.

# Stage 1: build the React dashboard (web/dist). Needs git to fetch the @0/ui +
# @0/tokens git dependencies.
FROM node:20-slim AS web
WORKDIR /web
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && corepack enable
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
# Embed the shared 0-i18n catalogs at the pinned rev (web/.0-i18n-ref). Without
# this the build is English-only (ZERO_I18N_DIR unset); releases embed the data.
RUN git clone --quiet https://github.com/forkable-co/0-i18n /0-i18n \
 && git -C /0-i18n checkout --quiet "$(cat .0-i18n-ref)"
ENV ZERO_I18N_DIR=/0-i18n
RUN pnpm build

# Stage 2: compile the server. rust-embed bakes /src/web/dist into the binary.
FROM rust:1-slim AS build
WORKDIR /src
# C toolchain for the bundled SQLite (libsqlite3-sys) and ring (rustls).
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential pkg-config \
 && rm -rf /var/lib/apt/lists/*
COPY . .
COPY --from=web /web/dist ./web/dist
RUN cargo build --release -p type0-server

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 type0 \
 && mkdir -p /data && chown type0 /data
COPY --from=build /src/target/release/type0-server /usr/local/bin/type0-server
USER type0
VOLUME ["/data"]
EXPOSE 4000
# Defaults suit a single-box SQLite deploy; override any TYPE0_* at runtime.
ENV TYPE0_BIND_ADDR=0.0.0.0:4000 \
    TYPE0_DATABASE_URL=sqlite:///data/type0.db
ENTRYPOINT ["type0-server"]

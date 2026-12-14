# syntax=docker/dockerfile:1

# 1. Dashboard assets (Vite). Only dist/assets is served.
FROM oven/bun:1 AS web
WORKDIR /src/frontend
COPY frontend/package.json frontend/bun.lock ./
RUN bun install --frozen-lockfile
COPY frontend/ ./
RUN bun run build

# 2. cargo-chef: dependencies become their own layer, so a code change
#    does not recompile them, and the layer is reusable from the CI cache.
FROM lukemathwalker/cargo-chef:latest-rust-1-bookworm AS chef
WORKDIR /src

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked \
 && mkdir -p /out/data \
 && cp target/release/merlin /out/merlin

# 3. Runtime: distroless (glibc + libgcc + CA certs; no shell, no package
#    manager), non-root. SQLite is bundled into the binary.
FROM gcr.io/distroless/cc-debian12:nonroot
WORKDIR /app
COPY --from=build /out/merlin /app/merlin
COPY --from=web /src/frontend/dist/assets /app/frontend/dist/assets
COPY --from=build --chown=nonroot:nonroot /out/data /data
ENV MERLIN_BIND=0.0.0.0:8080 \
    MERLIN_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8080
ENTRYPOINT ["/app/merlin"]

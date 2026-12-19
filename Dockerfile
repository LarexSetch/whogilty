# One image with one binary: API, MCP server and UI. The models are external.
# The UI is the same for every platform, so it is built without emulation.
FROM --platform=$BUILDPLATFORM node:22-alpine AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui .
RUN npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY app app
COPY backend backend
COPY evaluator evaluator
COPY mcp-gateway mcp-gateway
COPY structure structure
COPY --from=ui /ui/dist /ui
ENV WHOGILTY_UI_DIST=/ui
RUN cargo build --release --locked -p whogilty

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/whogilty /usr/local/bin/whogilty
# All interfaces of the container. The published port decides who can reach it.
ENV CONFIG_PATH=/data/config.yaml \
    APP_HOST=0.0.0.0:2033 \
    RUST_LOG=info
VOLUME /data
EXPOSE 2033
CMD ["whogilty"]

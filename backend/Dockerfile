# Build context: the repository root (Cargo workspace).
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY backend backend
COPY evaluator evaluator
COPY mcp-gateway mcp-gateway
RUN cargo build --release -p whogilty-backend
# Bake the embedding model into the image: no download at runtime.
RUN MODEL_CACHE_DIR=/models /src/target/release/whogilty-backend --download-model

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/whogilty-backend /usr/local/bin/whogilty-backend
COPY --from=build /models /models
ENV MODEL_CACHE_DIR=/models \
    CONFIG_PATH=/data/config.yaml \
    BIND_ADDR=0.0.0.0:8080 \
    RUST_LOG=info
VOLUME /data
EXPOSE 8080
CMD ["whogilty-backend"]

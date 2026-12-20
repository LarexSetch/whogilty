# The backend with the built UI. The runner is not included: it runs on the machine with the code.
FROM node:22-alpine AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

FROM rust:1-slim-bookworm AS backend
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY backend/ backend/
# A member of the workspace: cargo needs it to resolve the lock file.
COPY runner/ runner/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p whogilty-backend \
    && cp target/release/whogilty-backend /usr/local/bin/

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 app && install -d -o app -g app /data
COPY --from=backend /usr/local/bin/whogilty-backend /usr/local/bin/
COPY --from=ui /src/ui/dist /app/ui
ENV BIND_ADDR=0.0.0.0:8080 DATABASE_PATH=/data/tasks.db UI_DIR=/app/ui
USER app
VOLUME /data
EXPOSE 8080
# The backend shuts down gracefully on SIGINT only.
STOPSIGNAL SIGINT
CMD ["whogilty-backend"]

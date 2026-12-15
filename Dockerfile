# Stage 1: Build static-friendly release binary
FROM rust:1-slim-bookworm AS builder
WORKDIR /app

# Cache dependencies
COPY Cargo.toml ./
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release && rm -rf src

# Build actual application
COPY src ./src
RUN touch src/main.rs && cargo build --release

# Stage 2: Minimal runtime image
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 1001 -m idebox \
    && mkdir -p /data \
    && chown idebox:idebox /data

COPY --from=builder /app/target/release/idebox-api /usr/local/bin/idebox-api

USER idebox
EXPOSE 3100
ENV PORT=3100 \
    DB_PATH=/data/idebox.db \
    PUBLIC_BASE_URL=https://api.idebox.my.id

ENTRYPOINT ["/usr/local/bin/idebox-api"]

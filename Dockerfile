FROM rust:1-slim-bookworm AS builder

# Install native build dependencies for OpenSSL and pkg-config
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY Cargo.toml Cargo.lock ./

# Pre-compile dependencies using dummy targets for layer caching
RUN mkdir src && \
    echo "fn main() {}" > src/main.rs && \
    echo "pub fn dummy() {}" > src/lib.rs && \
    cargo build --release --locked || true && \
    rm -rf src target/release/.fingerprint/pixel-* \
    target/release/deps/pixel* \
    target/release/deps/libpixel*

COPY src ./src

RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 pixel \
    && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin pixel

WORKDIR /app

COPY --from=builder /app/target/release/pixel_archives /app/pixel_archives
RUN chown root:root /app/pixel_archives && chmod 0555 /app/pixel_archives

ENV RUST_LOG=info \
    HOST=0.0.0.0 \
    PORT=8080 \
    SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt

USER 10001:10001

EXPOSE 8080

ENTRYPOINT ["/app/pixel_archives"]

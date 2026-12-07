# Multi-stage build for VoceChat Server (Rust)
FROM rust:1-bookworm AS builder

WORKDIR /usr/src/vocechat-server

# Copy manifests, workspace crates, migrations, compile-time certs/templates, and source
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations
COPY cert/ca.crt cert/ca.key ./cert/
COPY config/templates ./config/templates
COPY src ./src

# Build release binary
RUN cargo build --release --bin vocechat-server

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tzdata \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /home/vocechat-server

COPY --from=builder /usr/src/vocechat-server/target/release/vocechat-server /home/vocechat-server/vocechat-server
COPY config /home/vocechat-server/config
COPY build/docker/docker-entrypoint.sh /docker-entrypoint.sh

# Normalize line endings (for Windows build hosts) and ensure executable permissions
RUN sed -i 's/\r$//' /docker-entrypoint.sh \
    && chmod +x /docker-entrypoint.sh /home/vocechat-server/vocechat-server \
    && mkdir -p /home/vocechat-server/data

ENV VOCECHAT_DATA_DIR="/home/vocechat-server/data" \
    VOCECHAT_TOKEN_URI="https://oauth2.googleapis.com/token" \
    RUST_LOG="vocechat=info,poem=warn"

EXPOSE 3000

STOPSIGNAL SIGTERM

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:3000/api/admin/system/version || exit 1

ENTRYPOINT ["/docker-entrypoint.sh"]
CMD ["config/config.toml", "--network.bind", "0.0.0.0:3000"]

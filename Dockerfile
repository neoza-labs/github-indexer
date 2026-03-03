# Multi-stage Dockerfile for github-indexer
# Build stage
FROM rust:1.75-slim as builder

WORKDIR /build

# Install build dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy manifests
COPY Cargo.toml Cargo.lock ./

# Create dummy source to build dependencies
RUN mkdir src && \
    echo "fn main() {}" > src/main.rs && \
    cargo build --release && \
    rm -rf src

# Copy actual source code
COPY src ./src
COPY migrations ./migrations

# Build the application
# Touch main.rs to ensure it gets rebuilt
RUN touch src/main.rs && \
    cargo build --release

# Runtime stage
FROM debian:bookworm-slim

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

# Create non-root user
RUN useradd -m -u 1000 indexer && \
    mkdir -p /app && \
    chown -R indexer:indexer /app

WORKDIR /app

# Copy binary from builder
COPY --from=builder /build/target/release/github-indexer /usr/local/bin/github-indexer

# Copy migrations
COPY --from=builder /build/migrations /app/migrations

# Copy default config (can be overridden via volume mount)
COPY config.yaml /app/config.yaml

# Switch to non-root user
USER indexer

# Set environment
ENV RUST_LOG=info

# Default to showing help
ENTRYPOINT ["github-indexer"]
CMD ["--help"]

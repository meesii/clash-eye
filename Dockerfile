FROM node:22-alpine AS web-builder
WORKDIR /app/web
COPY web/package*.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS server-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY server ./server
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --locked || cargo build --release

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/*
ENV TZ=Asia/Shanghai
ENV CLASH_EYE_CONFIG=/data/config.toml
WORKDIR /app
COPY --from=server-builder /app/target/release/clash-eye /usr/local/bin/clash-eye
VOLUME ["/data"]
EXPOSE 8090
ENTRYPOINT ["/usr/local/bin/clash-eye"]

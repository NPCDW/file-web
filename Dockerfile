FROM rust:latest AS rust-build

RUN apt-get update && apt-get install -y musl-tools gcc-aarch64-linux-gnu \
    && rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl

ARG TARGETARCH
RUN if [ "$TARGETARCH" = "amd64" ]; then \
        RUST_TARGET="x86_64-unknown-linux-musl"; \
    else \
        RUST_TARGET="aarch64-unknown-linux-musl"; \
    fi \
    && mkdir /usr/src/file-web \
    && cp -r /usr/src/file-web /tmp/build-src || true

WORKDIR /usr/src/file-web
COPY ./src-api/Cargo.toml ./Cargo.lock ./
COPY ./src-api/src ./src
COPY ./src-api/tests ./tests
# 先跑测试再构建产物，测试不过就不会产出有问题的镜像。
RUN RUST_TARGET=$([ "$TARGETARCH" = "amd64" ] && echo "x86_64-unknown-linux-musl" || echo "aarch64-unknown-linux-musl") \
    && cargo test --target "$RUST_TARGET" \
    && cargo build --release --target "$RUST_TARGET" \
    && mkdir -p /app \
    && cp "target/$RUST_TARGET/release/file-web" /app/file-web

FROM node:lts AS node-build

WORKDIR /app/
COPY ./ ./
RUN npm install -g pnpm
RUN pnpm install
RUN pnpm run build


FROM debian:bookworm-slim

WORKDIR /app
RUN apt-get update && apt-get install -y openssl ca-certificates
COPY --from=rust-build /app/file-web /app/file-web
COPY --from=node-build /app/dist /app/ui

RUN chmod +x /app/file-web \
    && ln -s /app/file-web /usr/local/bin/file-web

CMD file-web

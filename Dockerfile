FROM rust:1.90-bookworm AS rust-build

WORKDIR /build
COPY src-api/Cargo.toml src-api/Cargo.lock ./
COPY src-api/src ./src
COPY src-api/tests ./tests
RUN cargo test --locked && cargo build --locked --release

FROM node:24-bookworm-slim AS node-build

WORKDIR /build
COPY package.json pnpm-lock.yaml ./
RUN npm install --global pnpm@12.23.0 && pnpm install --frozen-lockfile
COPY index.html tsconfig.json vite.config.ts ./
COPY public ./public
COPY src ./src
RUN pnpm test && pnpm run build

FROM debian:bookworm-slim

WORKDIR /app
RUN mkdir -m 0700 /app/config \
    && mkdir /data \
    && ln -s /data /app/data \
    && chown 10001:10001 /app/config /data
COPY --from=rust-build /build/target/release/file-web /app/file-web
COPY --from=node-build /build/dist /app/dist
ENV FILE_WEB_BIND=0.0.0.0:8080
USER 10001:10001
EXPOSE 8080
CMD ["/app/file-web"]

FROM rust:1.85-slim@sha256:9f841bbe9e7d8e37ceb96ed907265a3a0df7f44e3737d0b100e7907a679acb36 AS builder
WORKDIR /app
COPY . .
RUN rustup component add clippy rustfmt
RUN cargo fmt --all -- --check \
    && cargo clippy --locked --workspace --all-targets -- -D warnings \
    && cargo test --locked --workspace \
    && cargo doc --locked --workspace --no-deps \
    && cargo build --locked --release --workspace

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN useradd --system --create-home --uid 10001 swiftdb
WORKDIR /data
COPY --from=builder /app/target/release/swiftdb /usr/local/bin/swiftdb
USER swiftdb
ENTRYPOINT ["swiftdb"]

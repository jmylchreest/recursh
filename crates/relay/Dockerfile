# Multi-stage build for the standalone recursh-relay server.
# Build from the repository root:
#   docker build -f crates/relay/Dockerfile -t recursh-relay .
FROM rust:1.97-slim-bookworm AS builder
WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY crates/core crates/core
COPY crates/store crates/store
COPY crates/cli crates/cli
COPY crates/relay-proto crates/relay-proto
COPY crates/relay crates/relay

RUN cargo build --release --locked --bin recursh-relay

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --create-home --home-dir /var/lib/recursh-relay recursh \
    && mkdir -p /var/lib/recursh-relay/mailbox \
    && chown -R recursh:recursh /var/lib/recursh-relay

COPY --from=builder /src/target/release/recursh-relay /usr/local/bin/recursh-relay

USER recursh
WORKDIR /var/lib/recursh-relay

EXPOSE 4433/udp 4434/tcp

ENTRYPOINT ["/usr/local/bin/recursh-relay"]
CMD ["--listen", "0.0.0.0:4433", "--tcp-listen", "0.0.0.0:4434"]

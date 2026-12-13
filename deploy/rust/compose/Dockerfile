# Source build for a local trial. Release images use deploy/rust/Dockerfile.
FROM rust:1.96.0-bookworm@sha256:5e2214abe154fe26e39f64488952e5c991eeed1d6d6da7cc8381ae83927f0cfc AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY migrations migrations
COPY pkg/httpapi/ui pkg/httpapi/ui
COPY skills/comitia skills/comitia
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --locked --profile dev --bin comitia-rs --config 'profile.dev.debug=0' && \
    cp target/debug/comitia-rs /comitia-rs

FROM cgr.dev/chainguard/wolfi-base@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
COPY --from=build --chmod=0555 /comitia-rs /usr/local/bin/comitia-rs
RUN mkdir -m 0700 /data && chown 65532:65532 /data
COPY --chmod=0555 deploy/rust/compose/start.sh /usr/local/bin/start
USER 65532:65532
ENV COMITIA_RS_SQLITE_PATH=/data/local/comitia.db
ENTRYPOINT ["/usr/local/bin/start"]

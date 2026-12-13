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

# Only the one-shot PostgreSQL setup job needs psql and the database socket.
FROM postgres:17-bookworm@sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7 AS setup
COPY --from=build --chmod=0555 /comitia-rs /usr/local/bin/comitia-rs
COPY deploy/rust/roles.sql deploy/rust/grants.sql deploy/rust/compose/setup.sh crates/comitia-postgres/src/runtime_privileges.sql /setup/
RUN mkdir -m 0700 /runtime && chown 65532:65532 /runtime
USER 65532:65532
ENTRYPOINT ["/bin/sh", "/setup/setup.sh"]

# Use the same pinned OpenSSL runtime to initialize the optional SSO trial.
FROM postgres:17-bookworm@sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7 AS demo-identity
COPY deploy/rust/compose/sso/prepare.sh deploy/rust/compose/sso/realm.json /demo/
RUN mkdir -m 0700 /tls /realm && mkdir -m 0755 /issuer && chown 1000:1000 /issuer /tls /realm
USER 1000:1000
ENTRYPOINT ["/bin/sh", "/demo/prepare.sh"]

FROM cgr.dev/chainguard/wolfi-base@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
COPY --from=build --chmod=0555 /comitia-rs /usr/local/bin/comitia-rs
RUN mkdir -m 0700 /data /runtime && chown 65532:65532 /data /runtime
COPY --chmod=0555 deploy/rust/compose/start.sh /usr/local/bin/start
USER 65532:65532
ENV COMITIA_DB=/data/local/comitia.db
ENTRYPOINT ["/usr/local/bin/start"]

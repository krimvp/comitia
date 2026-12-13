# Build context is the verified version directory created by release.py.
FROM cgr.dev/chainguard/wolfi-base@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
COPY --chown=0:0 --chmod=0555 comitia-rs /usr/local/bin/comitia-rs
USER 65532:65532
RUN ["/usr/local/bin/comitia-rs", "version"]
ENTRYPOINT ["/usr/local/bin/comitia-rs"]
# Keep the server in production mode even if TOML or the environment omits it.
CMD ["--production", "true", "--config", "/etc/comitia/config.toml", "serve", "--listen", "127.0.0.1:8390"]

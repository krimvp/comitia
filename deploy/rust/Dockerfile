# Build context is the verified version directory created by release.py.
FROM ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391
COPY --chown=0:0 --chmod=0555 comitia-rs /usr/local/bin/comitia-rs
USER 65532:65532
RUN ["/usr/local/bin/comitia-rs", "version"]
ENTRYPOINT ["/usr/local/bin/comitia-rs"]
CMD ["--config", "/etc/comitia/config.toml", "serve", "--listen", "127.0.0.1:8390"]

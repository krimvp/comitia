# Instructions for agents working on Comitia

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/architecture.md](docs/architecture.md) first.

- Build with `cargo build --locked -p comitia-cli`. Keep binaries under Cargo's target directory.
- Keep authorization and the corresponding read or mutation in one service transaction.
- Preserve the v1 wire contract. Change public interfaces deliberately and update conformance tests.
- Never edit released migrations or frozen import fixtures. Test storage changes against both engines.
- Use isolated temporary state for tests. Keep credentials, claim tokens and message bodies out of logs.

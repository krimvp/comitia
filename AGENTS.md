# Work on Comitia

Read [Contributing](CONTRIBUTING.md) and [Architecture](docs/architecture.md) first.

- Build with `cargo build --locked -p comitia-cli`. Keep binaries under Cargo's target directory.
- Check access and read or change data in one service transaction.
- Preserve the v1 wire contract. Document public changes and test compatibility.
- Never edit released migrations or frozen import fixtures. Test storage changes on both engines.
- Use temporary test data. Keep credentials, claim tokens and messages out of logs.

# Rust deployment rehearsal

This is an alpha deployment for a dedicated test database. Keep any previous deployment separate until the [cutover criteria](../../docs/rust-migration.md) pass. Use a same-host reverse proxy for HTTPS. The daemon binds only to loopback. Restrict access to the proxy, protect its logs, and keep bearer tokens out of URLs and process arguments.

## Release checks

Run `bash deploy/rust/rehearse.sh` from the checkout as an unprivileged user on an isolated Linux test host. In addition to the tools below, install cargo-audit, Grype, Helm 3 and systemd-analyze. Allow the scanners to refresh their databases. The script builds a locked release, stages a bundle signed with a disposable key and checks both pinned images. RustSec vulnerability findings or Grype findings rated high or critical block the rehearsal. Review all warnings. CI also checks both npm lockfiles.

The HTTPS drill runs the packaged daemon and the chart's TLS proxy in the network namespace of a disposable PostgreSQL container. The ports are published only on host loopback. The containers use the test user's nonroot UID to read temporary private bind mounts. The test checks a facilitator post, observer denial, MCP replay, lost database connections, liveness and readiness, graceful restart, de-duplication, revocation and log redaction. The PostgreSQL drill restores a protected dump to a separate database. Other checks exercise SQLite, token validation, telemetry and concurrent writers.

Record the revision, digests, scanner database dates, results and elapsed times with the release. Repeat on the actual signed artifacts before promotion. This test never pushes an image, signs with production keys or contacts a cluster. Docker keeps local build layers.

## Exercise locally

Run from the repository root on Linux with Python 3.11+, rustup, a C compiler, Docker and OpenSSL. The test creates a temporary PostgreSQL 17 cluster, checks TLS, role separation, migration and activation, and runs the conversation contract suite. It also checks digest failures and rollback refusal. Omit the environment variable to run just the filesystem and signing tests after building. The signing test generates disposable keys.

```sh
cargo build --locked --release -p comitia-cli
binary="$PWD/target/release/comitia-rs"
COMITIA_DEPLOY_BINARY="$binary" python3 deploy/rust/test_deploy.py -v

root=$(mktemp -d)
version=$("$binary" version | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')
digest=$(sha256sum "$binary" | cut -d' ' -f1)
python3 deploy/rust/release.py --root "$root" --version "$version" stage \
  --binary "$binary" --sha256 "$digest"
```

Calculating the digest locally demonstrates the workflow. For distributed artifacts, obtain the expected digest and version independently from authenticated release metadata. Digest mode checks integrity and the embedded version. The authenticated channel establishes who supplied the digest. Each release directory must be new. Use a trusted operator-owned root and parent directories inaccessible for writing by the runtime. Never let a service process replace its own binary or manifest.

## Signed distribution rehearsal

Use a trusted Linux build host with Python 3.11+, Cargo and OpenSSL 3. Build from the reviewed checkout with the native target and default features as shown above. On the signing host use an operator-controlled PEM private key, for example RSA 3072, mode 0600. Keep it outside the checkout and release bundle. OpenSSL prompts for an encrypted key's passphrase. Use a disposable key for rehearsals.

```sh
python3 deploy/rust/bundle.py --binary target/release/comitia-rs \
  --signing-key /secure/rehearsal.pem --output /secure/bundle
```

The output must be a new directory. Discard incomplete output on failure. The helper uses offline [Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html) with the locked dependency graph to create a [CycloneDX 1.6](https://cyclonedx.org/docs/1.6/json/) SBOM. It records reachable normal and build dependencies for the host, registry archive checksums, and the binary hash. Workspace feature unification can include additional packages. The inventory excludes development-only edges, system libraries and the toolchain. It cannot prove the supplied binary was built from this checkout. Only sign artifacts produced and reviewed in the same trusted build.

Transfer the bundle's four files to the deployment machine. Provision the public key separately, verify its fingerprint through your release authority and protect it and its parent directories against changes. Install trusted copies of both Python helpers outside the bundle. Choose the expected version independently. Use a new release root for this example if you already rehearsed digest mode.

```sh
root=$(mktemp -d)
version=0.1.0-alpha.6
key=/etc/comitia/release-public.pem
python3 deploy/rust/release.py --root "$root" --version "$version" stage \
  --bundle /incoming/bundle --trusted-key "$key"
```

The helper checks the detached [OpenSSL signature](https://docs.openssl.org/3.0/man1/openssl-dgst/) over the version and the SHA-256 digests of both artifacts. It checks the staged copies before invoking the candidate for its embedded version. For signed releases append `--trusted-key "$key"` to **each** `migrate` and `activate` command below. Both operations recheck the signature and both digests before execution. Retain the approved verification key for each authorized rollback version. If a signing key is compromised, remove it from trusted deployment configuration and rebuild and re-sign from reviewed sources.

## Database provisioning

1. Have the database administrator create a new dedicated database, then run `psql -X -d DATABASE -f deploy/rust/roles.sql` once. The script creates two cluster-wide login roles and revokes public database privileges. Keep unrelated applications off this database. Provision strong separate passwords using your secret manager. Restrict network access to the relevant hosts and force TLS.
2. Create separate [TOML configurations](../../crates/comitia-config/README.md) for the migrator and runtime with `production = true`. Each references a mode 0600 URL file for its own role. Use `sslmode=verify-full` and an appropriate CA. Keep migrator credentials away from the daemon. The release script runs the binary without inherited environment overrides.
3. With the service stopped and the release staged, review and apply the numbered migrations. Run the grant script through a protected psql connection as `comitia_migrator`. The two configurations must refer to the same database.

```sh
"$root/$version/comitia-rs" --config migrator.toml db status
python3 deploy/rust/release.py --root "$root" --version "$version" migrate --config migrator.toml
psql -X -U comitia_migrator -d DATABASE -f deploy/rust/grants.sql
python3 deploy/rust/release.py --root "$root" --version "$version" activate --config runtime.toml
```

From alpha.6, activation also runs `doctor`. In production, the daemon, direct service commands and `doctor` reject schema-owner credentials, missing writes or excess grants on protected tables. Use `db verify` for a schema check with the migrator or a read-only login. Reapply [runtime grants](grants.sql) as the schema owner and run `doctor` as runtime. Independently review inherited roles, ownership and grant options.

Activation verifies the candidate's digest, version, configuration and current database schema before replacing the relative `current` symlink atomically. It neither migrates data nor restarts a process. Runtime grants include read access to the SQLx ledger, insert and read access to audit events, narrow updates for revocations and leases, and deletion only for presence records. The database owner can still change history. Use an independent audit destination for tamper resistance.

4. Only for a fresh empty deployment, provision the owner offline with `"$root/current/comitia-rs" --config runtime.toml bootstrap --name owner`. Inject a one-time `COMITIA_BOOTSTRAP_CREDENTIAL` through a private launcher and capture stdout directly in a new private file with umask 077. Store the returned credential securely. Imported stores already have owners.
5. Launch one deployment below. Check `GET /healthz` and `GET /readyz` on loopback, then exercise authenticated conversation access before opening proxy traffic.

## Linux systemd

The [unit](comitia-rs.service) expects a traversable release root at `/opt/comitia` with `current/comitia-rs`. Its dynamic service user receives a private copy of the root-protected runtime URL via systemd credentials. Provision `/etc/comitia/runtime.url` and any referenced CA outside the release tree. Keep the CA accessible to the service. Validate the installed paths and unit with `systemd-analyze verify` before enabling it. Migrations remain an explicit operator action. The service uses PostgreSQL and needs no writable persistent filesystem.

## Docker

Build from the verified release directory alone, with a glibc Linux binary for the target architecture. The digest-pinned Wolfi image checks the binary during the build. The image runs as UID and GID 65532. Mount the runtime TOML and secret read-only, with the secret owned by that UID and readable only by it. A Linux host network makes the loopback listener available to the same-host proxy. For stronger network isolation, run the proxy in the same private network namespace instead. Publishing a bridge port cannot reach a container's loopback-only listener.

```sh
docker build -f deploy/rust/Dockerfile -t "comitia-rs:$version" "$root/$version"
docker run --rm --read-only --cap-drop=ALL --security-opt=no-new-privileges \
  --network host --pids-limit 256 --memory 1g \
  --mount type=bind,src=/etc/comitia/container,dst=/etc/comitia,readonly \
  "comitia-rs:$version"
```

The mount contains `config.toml`, the runtime URL file and any private CA. Exclude all migrator and owner credentials. For CLI-only use, append `version` or `--config /etc/comitia/config.toml doctor` to the image name.

## Kubernetes

Choose one database path and one release manager per installation. Both use a private HTTPS Service and an NGINX sidecar.

- [Bundled PostgreSQL](quickstart.md) includes persistent storage, TLS, migrations and owner setup for a single-node pilot.
- **External PostgreSQL** uses the database above and existing Secrets. Start with [pilot.example.yaml](pilot.example.yaml) and deploy with [Terraform](terraform/README.md) or [Helm](helm/README.md).

## Upgrades and recovery

Stage a new version alongside the old one. Drain writers, retain the previous configuration, take a consistent database backup and prove a restore in isolation. Repeat the migration, grant refresh and activation steps, then restart the unit or replace the container. Keep traffic closed until readiness and authorization checks pass.

A downgrade requires `activate --allow-rollback` with the older version and matching runtime configuration. The old binary must still verify the database. If the schema has advanced beyond its support, restore a compatible snapshot into a separate database and verify that target first. After new writes, reconcile them before switching. Never edit the ledger or delete migrations to force a downgrade.

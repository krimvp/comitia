# Deploy Comitia

Comitia is in alpha. Use a separate test database until you meet the
[release criteria](../../docs/rust-migration.md). Keep the previous service
and its data intact.

| Where you want to run it | Start here |
| --- | --- |
| Local machine with SQLite | [Try the demo](../../docs/USING-COMITIA.md#isolated-demo) |
| Kubernetes with a test database | [Install the PostgreSQL pilot](quickstart.md) |
| Kubernetes with your own PostgreSQL | [Helm](helm/README.md) or [Terraform](terraform/README.md) |
| Linux host with PostgreSQL | [Stage a release](#signed-distribution-rehearsal), then choose [systemd](#linux-systemd) or [Docker](#docker) |

The daemon listens on loopback. Put an HTTPS proxy on the same host or in
the same pod. Restrict access, protect logs and keep tokens out of URLs and
command arguments. Run commands from the repository root.

## Release checks

Use an unprivileged account on an isolated Linux host. Install Python 3.11+,
rustup, a C compiler, Docker, OpenSSL 3, cargo-audit, Grype, Helm 3 and
systemd-analyze. Allow the scanners to update their databases.

```sh
bash deploy/rust/rehearse.sh
```

[The rehearsal](rehearse.sh) builds and signs a test bundle with a temporary
key. It scans the runtime and proxy images, checks the service unit and tests
SQLite, PostgreSQL, HTTPS, access control, replay, recovery and concurrent
writes. It leaves local Docker layers. It never publishes images or contacts
a cluster.

RustSec findings and high or critical Grype findings block the release. Review
warnings too. Record the revision, digests, scanner dates, results and elapsed
time. Repeat the checks on the signed artifacts you plan to ship.

## Exercise locally

For a shorter check, build the binary and run [the deployment tests](test_deploy.py).
They use a temporary PostgreSQL 17 database and disposable keys.

```sh
cargo build --locked --release -p comitia-cli
COMITIA_DEPLOY_BINARY="$PWD/target/release/comitia-rs" python3 deploy/rust/test_deploy.py -v
```

Omit `COMITIA_DEPLOY_BINARY` for the file and signature tests alone.

## Signed distribution rehearsal

### Build and sign

Build on a trusted host from a reviewed checkout. Use the native target and
default features. Keep the signing key outside the checkout and bundle.
Use a private PEM file with mode `0600` and a disposable key for rehearsals.

```sh
python3 deploy/rust/bundle.py --binary target/release/comitia-rs \
  --signing-key /secure/rehearsal.pem --output /secure/bundle
```

[The builder](bundle.py) needs a new output directory. Discard partial output.
Its CycloneDX inventory uses locked, offline Cargo metadata. It covers the
binary, registry checksums and reachable build and runtime packages. It
excludes development-only dependencies, system libraries and the toolchain.
Build and sign together so the inventory describes what you ship.

### Stage and verify

Transfer all four bundle files. Obtain the expected version and trusted public
key independently. Check the key fingerprint with your release authority.
Protect the key, [release helper](release.py), [bundle helper](bundle.py) and
parent directories from writes by the service.

Use an existing operator-owned release root and a new version directory.
Set these shell variables for the commands below.

```sh
root=/opt/comitia
version=0.1.0-alpha.6
key=/etc/comitia/release-public.pem
```

```sh
python3 deploy/rust/release.py --root "$root" --version "$version" stage \
  --bundle /incoming/bundle --trusted-key "$key"
```

The helper checks the signature, hashes and embedded version. It repeats
verification before migration and activation. Retain trusted keys for approved
rollback versions. If a signing key leaks, withdraw trust and rebuild and
sign from reviewed sources.

For a binary delivered through an authenticated channel, you can stage with
`--binary PATH --sha256 DIGEST` instead of the bundle and key options. Obtain
the digest independently. Omit `--trusted-key` in later steps only for that mode.

## Database provisioning

**For a new database**, have the administrator run
`psql -X -d DATABASE -f deploy/rust/roles.sql` once. [The script](roles.sql)
creates two cluster-wide logins and revokes public database privileges. Keep
the database dedicated to Comitia. Require TLS and restrict network access.

Set separate passwords through your secret manager. Prepare two
[configuration files](../../crates/comitia-config/README.md) for the same
database. Set `production = true`. Each role needs its own private URL file
with mode `0600`, `sslmode=verify-full` and a trusted CA.

| Login | File | Purpose |
| --- | --- | --- |
| `comitia_migrator` | `migrator.toml` | Own the schema, apply migrations and grant access |
| `comitia_runtime` | `runtime.toml` | Run the service with limited access |

**Stop writers first.** Review the pending migrations. Set `DATABASE` in
the command below to the verified database name and use a protected psql
connection. Stop on any error.

```sh
"$root/$version/comitia-rs" --config migrator.toml db status
python3 deploy/rust/release.py --root "$root" --version "$version" migrate \
  --config migrator.toml --trusted-key "$key"
```

Apply [runtime grants](grants.sql) as the schema owner. Review role membership,
ownership and grant options separately.

```sh
psql -X -U comitia_migrator -d DATABASE -f deploy/rust/grants.sql
python3 deploy/rust/release.py --root "$root" --version "$version" activate \
  --config runtime.toml --trusted-key "$key"
```

Activation checks configuration and schema. From alpha.6 it also runs
`doctor` to check runtime rights. Success switches the `current` link.
You still need to restart the process. Keep a separate audit copy because
the database owner can change history.

**Only on an empty installation**, run
`"$root/current/comitia-rs" --config runtime.toml bootstrap --name owner`
offline. Supply a one-time `COMITIA_BOOTSTRAP_CREDENTIAL` through a private
launcher. Write stdout directly to a new private file with `umask 077`.
Store the credential securely. Imported stores already have owners.

## Linux systemd

The [service unit](comitia-rs.service) runs `/opt/comitia/current/comitia-rs`.
Allow the service to traverse that path. Keep `/etc/comitia/runtime.url`
under root control. systemd gives the service a private copy. Make the CA
readable by the service. Run `systemd-analyze verify` on the installed unit
before enabling it.

## Docker

Build from the verified release directory alone. Use a glibc Linux binary for
the target architecture. The [image](Dockerfile) checks its version at build time.

```sh
docker build -f deploy/rust/Dockerfile -t "comitia-rs:$version" "$root/$version"
```

Mount only `config.toml`, the runtime URL file and any private CA. Give UID
65532 sole read access to the URL file. Keep owner and migrator credentials
out of the container.

```sh
docker run --rm --read-only --cap-drop=ALL --security-opt=no-new-privileges \
  --network host --pids-limit 256 --memory 1g \
  --mount type=bind,src=/etc/comitia/container,dst=/etc/comitia,readonly \
  "comitia-rs:$version"
```

On Linux the host proxy can now reach loopback. For stronger isolation, put
both processes in one private network namespace. A published bridge port
cannot reach the daemon's loopback address.

## Kubernetes

Use one release manager. The [pilot](quickstart.md) includes PostgreSQL.
For your own database, start with [the example](pilot.example.yaml) and
choose [Helm](helm/README.md) or [Terraform](terraform/README.md).

## Upgrades and recovery

1. Stage the new version alongside the old one. Keep the old configuration.
2. Stop writes. Back up the database and [test a restore](../../docs/backup-restore.md).
3. Repeat [migration, grants and activation](#database-provisioning). Restart
   the service. Check `/healthz`, `/readyz` and authenticated access before
   opening traffic.
4. To revert, use `activate --allow-rollback` with the old version and its
   configuration. If it cannot verify the schema, restore a compatible backup
   into a separate database. Reconcile later writes before switching. Never
   edit the migration ledger to force a downgrade.

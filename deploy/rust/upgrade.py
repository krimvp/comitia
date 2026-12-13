"""Back up and upgrade a dedicated external PostgreSQL store during maintenance."""
import argparse
import fcntl
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile
import tomllib
from urllib.parse import parse_qsl, unquote, urlsplit

import release

HERE = Path(__file__).resolve().parent
ROLES = ("migrator", "runtime", "backup")


class Refused(ValueError):
    """Safe operator-facing diagnostic."""


def private(path, directory=False):
    mode = path.lstat()
    kind = stat.S_ISDIR if directory else stat.S_ISREG
    if not kind(mode.st_mode) or mode.st_uid != os.getuid() or mode.st_mode & 0o077:
        raise Refused("use private operator-owned files and directories")


def connections(settings, work):
    """Use one snapshot of all three credentials. Never put passwords in arguments."""
    private(settings, True)
    target = None
    passwords = []
    for role in ROLES:
        path = settings / (role + ".url")
        private(path)
        if path.stat().st_size > 8192:
            raise Refused("oversized URL file")
        text = path.read_text().rstrip("\r\n")
        url = urlsplit(text)
        options = dict(parse_qsl(url.query, strict_parsing=True))
        password = unquote(url.password or "", errors="strict")
        ca = options.get("sslrootcert", "")
        if (url.scheme not in ("postgres", "postgresql") or url.username != "comitia_" + role
                or not re.fullmatch(r"[a-zA-Z0-9.-]+", url.hostname or "")
                or not re.fullmatch(r"/[a-zA-Z0-9_-]+", url.path) or url.port == 0
                or not password or any(ch in password for ch in "\0\r\n")
                or options.get("sslmode") != "verify-full" or not Path(ca).is_absolute()
                or any(ch in ca for ch in "\0\r\n")):
            raise Refused("check database URL, account and TLS settings")
        current = (url.hostname, url.port or 5432, url.path[1:], ca)
        if target and target != current:
            raise Refused("the three accounts must use one host, port, database and CA")
        target = current
        passwords.append(password)
        (work / path.name).write_text(text)
    if len(set(passwords)) != len(ROLES):
        raise Refused("use distinct account passwords")
    host, port, database, ca = target
    pgpass = work / "pgpass"
    with pgpass.open("x") as stream:
        for role, password in zip(ROLES, passwords):
            escaped = password.replace("\\", "\\\\").replace(":", "\\:")
            stream.write(f"{host}:{port}:{database}:comitia_{role}:{escaped}\n")
    # Keep the existing pg_dump helper and psql on the exact same endpoint.
    service = work / "pg_service.conf"
    service.write_text("".join(
        f"[comitia_{role}]\nhost={host}\nport={port}\ndbname={database}\n"
        f"user=comitia_{role}\nsslmode=verify-full\nsslrootcert={ca}\n" for role in ROLES))
    return {**{k: v for k, v in os.environ.items() if k in ("PATH", "LD_LIBRARY_PATH")},
            "PGSERVICEFILE": str(service), "PGPASSFILE": str(pgpass), "PGCONNECT_TIMEOUT": "10"}


def psql(env, role, statement):
    return subprocess.run(
        ["psql", "-XqAt", "--no-password", "-v", "ON_ERROR_STOP=1", f"service=comitia_{role}"],
        input=statement, env=env, text=True, capture_output=True, check=True, timeout=90,
    ).stdout.strip()


def require_idle(env):
    # Even idle pools count. Leave the service paused throughout the change.
    idle = psql(env, "migrator", """
        SELECT current_user = 'comitia_migrator' AND NOT pg_is_in_recovery() AND NOT EXISTS (
            SELECT 1 FROM pg_stat_activity WHERE datname=current_database()
            AND pid <> pg_backend_pid() AND usename IS NOT NULL
        );
    """)
    if idle != "t":
        raise Refused("expected an idle primary database, stop writers and close other clients")


def snapshot(env, backups):
    private(backups, True)
    path = Path(subprocess.run(
        ["bash", HERE / "postgres-snapshot.sh", backups.resolve()], env=env, check=True,
        text=True, capture_output=True, timeout=7200).stdout.strip())
    subprocess.run(["sha256sum", "--check", "comitia.sha256"], cwd=path, env=env,
                   check=True, capture_output=True, timeout=7200)
    if "TABLE DATA comitia _sqlx_migrations " not in (path / "contents.txt").read_text():
        raise Refused("archive has no migration history")
    subprocess.run(["pg_restore", "--exit-on-error", "--file=" + os.devnull, path / "comitia.dump"],
                   env=env, check=True, capture_output=True, timeout=7200)
    print(f"Verified backup contents, inventory and checksum at {path}", flush=True)


def upgrade(args, work):
    expected = tomllib.loads((HERE.parents[1] / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    release.version_key(expected)
    if args.version != expected:
        raise Refused("use grants and tools from the matching release checkout")
    root = args.root.lstat()
    if not stat.S_ISDIR(root.st_mode) or root.st_uid != os.getuid() or root.st_mode & 0o022:
        raise Refused("use an operator-owned release root protected from other writers")
    # Serialize with release.py until both migrations and grants have been checked.
    with (args.root / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        locked_upgrade(args, work, expected)


def locked_upgrade(args, work, expected):
    current = args.root / "current"
    if current.is_symlink() and release.version_key(os.readlink(current)) > release.version_key(expected):
        raise Refused("cannot migrate to an older release")
    candidate = release.verify(args.root / expected, expected, args.trusted_key)
    env = connections(args.settings, work)

    def cli(role, *cmd):
        return release.invoke(candidate, "--production", "true", "--postgres-url-file",
                              work / (role + ".url"), *cmd)

    for role in ROLES:
        cli(role, "config", "validate")
    private(args.backups, True)
    require_idle(env)
    status = cli("migrator", "db", "status")
    if status["backend"] != "postgres" or status["version"] < 1:
        raise Refused("upgrade requires an initialized PostgreSQL database")
    if psql(env, "runtime", "SELECT current_user") != "comitia_runtime":
        raise Refused("incorrect runtime login")
    if psql(env, "backup", """
            SELECT current_user = 'comitia_backup'
            AND NOT has_database_privilege(current_database(), 'CREATE')
            AND NOT has_schema_privilege('comitia', 'CREATE')
            AND NOT EXISTS (
                SELECT 1 FROM pg_roles WHERE
                    (rolname = current_user AND
                     (rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls))
                    OR (rolname <> current_user AND pg_has_role(oid, 'MEMBER'))
            )
            AND NOT EXISTS (
                SELECT 1 FROM pg_tables WHERE schemaname='comitia' AND
                 (NOT has_table_privilege(quote_ident(schemaname)||'.'||quote_ident(tablename), 'SELECT')
                  OR has_any_column_privilege(quote_ident(schemaname)||'.'||quote_ident(tablename),
                                              'INSERT,UPDATE')
                  OR has_table_privilege(quote_ident(schemaname)||'.'||quote_ident(tablename),
                                         'DELETE,TRUNCATE'))
            );
            """) != "t":
        raise Refused("use a separate read-only backup account with access to every Comitia table")
    print(f"Database schema {status['version']}, pending migrations {status['pending']}.", flush=True)
    if not args.apply:
        print("Preflight passed. No changes made.")
        return
    require_idle(env)
    print("Creating a protected PostgreSQL backup.", flush=True)
    snapshot(env, args.backups)
    require_idle(env)
    if cli("migrator", "db", "status") != status:
        raise Refused("migration history changed during backup")
    print("Applying pending migrations.", flush=True)
    if cli("migrator", "db", "migrate")["status"] != "current":
        raise Refused("migration incomplete")
    print("Refreshing runtime and backup grants.", flush=True)
    psql(env, "migrator", (HERE / "grants.sql").read_text())
    psql(env, "migrator", "GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO comitia_backup;")
    print("Checking runtime privileges and schema.", flush=True)
    if cli("runtime", "doctor")["database"]["status"] != "current":
        raise Refused("runtime verification failed")
    print("Schema and runtime grants verified. The helper leaves application writers stopped.")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for option in ("root", "trusted-key", "settings", "backups"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--apply", action="store_true", help="Back up and migrate after preflight")
    try:
        with tempfile.TemporaryDirectory() as temporary:
            upgrade(parser.parse_args(), Path(temporary))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        # Never echo credential parsing errors, libpq output, or connection strings.
        message = str(error) if isinstance(error, Refused) else "check settings, signatures, active users and database status"
        raise SystemExit(f"Upgrade stopped. Keep writers offline. {message}") from None

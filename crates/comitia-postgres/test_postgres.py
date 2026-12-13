"""Run from the repository root with Python 3, Cargo and Docker.

All database mutations target a disposable PostgreSQL container on loopback.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

IMAGE = "postgres:17-alpine@sha256:69bacad2d537e24ac7f3e54cf875c3f0c2e8a985a40db3f63d27ab777748cd67"


def docker(*args, stdin=None):
    return subprocess.run(
        ["docker", *args], input=stdin, text=True, capture_output=True,
        check=True, timeout=180,
    ).stdout.strip()


def exercise(container, directory, binary):
    def sql(statement):
        return docker("exec", "-i", container, "psql", "-qAt", "-U", "postgres",
                      "-v", "ON_ERROR_STOP=1", stdin=statement)

    for _ in range(60):
        try:
            docker("exec", container, "pg_isready", "-h", "127.0.0.1", "-U", "postgres")
            break
        except subprocess.CalledProcessError:
            time.sleep(0.5)
    else:
        raise RuntimeError("PostgreSQL container did not become ready")

    port = int(docker("port", container, "5432/tcp").split(":")[-1])
    passwords = {role: secrets.token_hex(32) for role in ("migrator", "reader")}
    for role, password in passwords.items():
        sql(f"CREATE ROLE {role} LOGIN PASSWORD '{password}'")
        secret = directory / role
        secret.write_text(f"postgresql://{role}:{password}@127.0.0.1:{port}/postgres?sslmode=disable")
        secret.chmod(0o600)
    sql("GRANT CREATE ON DATABASE postgres TO migrator")

    def command(action, role="migrator", fail=False):
        result = subprocess.run(
            [binary, "--postgres-url-file", directory / role, "db", action],
            env={k: v for k, v in os.environ.items()
                 if not k.startswith(("COMITIA_RS_", "PG"))},
            capture_output=True, text=True, timeout=45,
        )
        for password in passwords.values():
            if password in result.stdout + result.stderr:
                raise RuntimeError("command leaked database credentials")
        if fail:
            assert result.returncode, f"{action} unexpectedly succeeded"
        else:
            assert result.returncode == 0, f"{action} failed: {result.stderr}"
            return json.loads(result.stdout)

    # Read-only checks on an empty database must not initialize any objects.
    assert command("status", "reader")["status"] == "pending"
    command("verify", "reader", fail=True)
    assert sql("SELECT to_regnamespace('comitia') IS NULL") == "t"
    override = subprocess.run(
        [binary, "--postgres-url-file", directory / "reader", "config", "validate"],
        capture_output=True, env={**os.environ, "PGPORT": str(port)},
    )
    assert override.returncode and b"environment overrides" in override.stderr

    # A failure near the end of the migration rolls back schema and history.
    sql("""
        CREATE FUNCTION fail_ddl() RETURNS event_trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF to_regclass('comitia.grants') IS NOT NULL THEN
                RAISE EXCEPTION 'injected DDL failure';
            END IF;
        END $$;
        CREATE EVENT TRIGGER inject_failure ON ddl_command_end
            WHEN TAG IN ('CREATE TABLE') EXECUTE FUNCTION fail_ddl();
    """)
    command("migrate", fail=True)
    assert sql("SELECT to_regnamespace('comitia') IS NULL") == "t"
    sql("DROP EVENT TRIGGER inject_failure")

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(command, ["migrate", "migrate"]))
    assert results[0] == results[1] == command("migrate")
    assert results[0]["version"] == 1 and results[0]["pending"] == 0
    assert sql("SELECT count(*) FROM comitia._sqlx_migrations") == "1"
    assert sql("SELECT to_regclass('public._sqlx_migrations') IS NULL") == "t"

    # Preserve the Go facilitator mask without permitting guidance by itself.
    sql("""
        INSERT INTO comitia.principals VALUES ('p', 'user', false, now());
        INSERT INTO comitia.sessions VALUES
            ('s', 'p', NULL, 'hash', now() + interval '1 day', NULL, now());
        INSERT INTO comitia.workspaces VALUES ('w', 'workspace', now());
        INSERT INTO comitia.contexts VALUES ('c', 'w', 'context', now());
        INSERT INTO comitia.grants VALUES
            ('g', 's', 'c', NULL, 's', 1073741825, now() + interval '1 hour', NULL, now());
        DO $$
        BEGIN
            UPDATE comitia.grants SET permissions = 1073741824;
            RAISE EXCEPTION 'guidance without read was accepted';
        EXCEPTION WHEN check_violation THEN NULL;
        END $$;
    """)

    sql("""
        GRANT USAGE ON SCHEMA comitia TO reader;
        GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO reader;
        ALTER ROLE reader SET default_transaction_read_only = on;
    """)
    assert command("verify", "reader") == command("status", "reader") == results[0]
    command("migrate", "reader", fail=True)

    def rejected():
        for action in ("status", "verify", "migrate"):
            command(action, fail=True)

    history = "comitia._sqlx_migrations"
    for change, restore in [
        ("success = false", "success = true"),
        ("version = 9999", "version = 1"),
        ("checksum = 'bad'", "checksum = original"),
    ]:
        if change.startswith("checksum"):
            sql(f"ALTER TABLE {history} ADD COLUMN original bytea; UPDATE {history} SET original = checksum")
        sql(f"UPDATE {history} SET {change}")
        rejected()
        sql(f"UPDATE {history} SET {restore}")
        command("verify")
    sql("ALTER TABLE comitia.grants DROP COLUMN permissions")
    rejected()
    sql(f"DROP TABLE {history}")
    rejected()


def main():
    subprocess.run(["cargo", "build", "--locked", "-p", "comitia-cli"], check=True)
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1"])
    binary = Path(json.loads(metadata)["target_directory"]) / "debug" / "comitia-rs"
    with tempfile.TemporaryDirectory() as temp:
        directory = Path(temp)
        env = directory / "init"
        env.write_text("POSTGRES_PASSWORD=" + secrets.token_hex(32))
        container = docker("run", "-d", "--rm", "--env-file", env,
                           "-p", "127.0.0.1::5432", IMAGE)
        try:
            exercise(container, directory, binary)
        finally:
            docker("rm", "-f", container)
    print("PostgreSQL migration checks passed")


if __name__ == "__main__":
    main()

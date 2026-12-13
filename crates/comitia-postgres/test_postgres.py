"""Run from the repository root with Python 3, Cargo, OpenSSL and Docker or PostgreSQL binaries.

All database mutations target a disposable PostgreSQL cluster on loopback.
"""
import argparse
from contextlib import contextmanager
import socket
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
from urllib.parse import quote

IMAGE = "postgres:17-alpine@sha256:69bacad2d537e24ac7f3e54cf875c3f0c2e8a985a40db3f63d27ab777748cd67"


def docker(*args, stdin=None):
    return subprocess.run(
        ["docker", *args], input=stdin, text=True, capture_output=True,
        check=True, timeout=180,
    ).stdout.strip()


def enable_tls(container, directory, sql):
    """Use a temporary private CA and a server certificate valid only for 127.0.0.1."""
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=directory, capture_output=True,
                       check=True, timeout=30)

    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=Comitia test CA", "-keyout", "ca.key", "-out", "ca.crt",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=pilot",
            "-keyout", "server.key", "-out", "server.csr")
    (directory / "extensions").write_text("subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")
    openssl("x509", "-req", "-days", "1", "-in", "server.csr", "-CA", "ca.crt",
            "-CAkey", "ca.key", "-CAcreateserial", "-out", "server.crt", "-extfile", "extensions")
    if container:
        for filename in ["server.crt", "server.key"]:
            docker("cp", directory / filename, f"{container}:/tmp/{filename}")
        docker("exec", container, "chown", "postgres", "/tmp/server.key", "/tmp/server.crt")
        docker("exec", container, "chmod", "600", "/tmp/server.key")
        cert = "/tmp"
    else:
        cert = str(directory).replace("'", "''")
    sql(f"""
        ALTER SYSTEM SET ssl_cert_file = '{cert}/server.crt';
        ALTER SYSTEM SET ssl_key_file = '{cert}/server.key';
        ALTER SYSTEM SET ssl = on;
        SELECT pg_reload_conf();
    """)
    for _ in range(20):
        if sql("SHOW ssl") == "on":
            return
        time.sleep(0.25)
    raise RuntimeError("failed to enable test database TLS")


@contextmanager
def cluster(directory, bindir, *, https=False):
    if bindir:
        # Keep the trust-authenticated admin socket inside TemporaryDirectory.
        # TCP always requires a password, even before TLS tests run.
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        data = directory / "data"
        env = {k: v for k, v in os.environ.items() if not k.startswith("PG")}
        def run(name, *args, stdin=None):
            return subprocess.run([bindir / name, *args], input=stdin, env=env, text=True,
                                  capture_output=True, check=True, timeout=90).stdout.strip()

        run("initdb", "-D", data, "-U", "postgres", "--no-locale", "-E", "UTF8",
            "--auth-host=scram-sha-256", "--auth-local=trust")
        run("pg_ctl", "-D", data, "-l", directory / "log", "-o",
            f"-p {port} -h 127.0.0.1 -k '{directory}' -c jit=off", "-w", "start")
        try:
            def sql(statement, database="postgres"):
                return run("psql", "-XqAt", "-h", directory, "-p", str(port),
                           "-U", "postgres", "-d", database, "-v", "ON_ERROR_STOP=1", stdin=statement)
            yield None, port, sql
        finally:
            run("pg_ctl", "-D", data, "-m", "fast", "-w", "stop")
        return

    env = directory / "init"
    env.write_text("POSTGRES_PASSWORD=" + secrets.token_hex(32))
    ports = ["-p", "127.0.0.1::5432"]
    if https:
        ports.extend(["-p", "127.0.0.1::8443"])
    container = docker("run", "-d", "--rm", "--env-file", env, *ports, IMAGE)
    try:
        for _ in range(60):
            try:
                docker("exec", container, "pg_isready", "-h", "127.0.0.1", "-U", "postgres")
                break
            except subprocess.CalledProcessError:
                time.sleep(0.5)
        else:
            raise RuntimeError("PostgreSQL container did not become ready")
        port = int(docker("port", container, "5432/tcp").split(":")[-1])

        def sql(statement, database="postgres"):
            return docker("exec", "-i", container, "psql", "-XqAt", "-U", "postgres", "-d", database,
                          "-v", "ON_ERROR_STOP=1", stdin=statement)
        yield container, port, sql
    finally:
        docker("rm", "-f", container)


def recovery(directory, binary, container, port, sql, bindir, source):
    """Rehearse the operator procedure with no owner or ACLs copied between databases."""
    import sys
    sys.path.insert(0, str(Path("tests/conformance").resolve()))
    from run import serve

    # Both libpq and the daemon verify the same test CA and server IP.
    client_port = 5432 if container else port
    backup, restore = secrets.token_hex(32), secrets.token_hex(32)
    sql(f"""
        CREATE ROLE backup LOGIN PASSWORD '{backup}';
        CREATE ROLE restorer LOGIN PASSWORD '{restore}';
        GRANT CONNECT ON DATABASE postgres TO backup;
        GRANT USAGE ON SCHEMA comitia TO backup;
        GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO backup;
        ALTER ROLE backup SET default_transaction_read_only = on;
        CREATE DATABASE rehearsal TEMPLATE template0;
        REVOKE ALL ON DATABASE rehearsal FROM PUBLIC;
        GRANT CONNECT, CREATE ON DATABASE rehearsal TO restorer;
        GRANT CONNECT ON DATABASE rehearsal TO reader;
    """)
    sql("REVOKE CREATE ON SCHEMA public FROM PUBLIC", "rehearsal")
    pgpass = directory / "pgpass"
    with os.fdopen(os.open(pgpass, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as stream:
        stream.write(f"127.0.0.1:{client_port}:postgres:backup:{backup}\n"
                     f"127.0.0.1:{client_port}:rehearsal:restorer:{restore}\n")
    work = Path(docker("exec", container, "mktemp", "-d")) if container else directory
    if container:
        for path in [pgpass, directory / "ca.crt"]:
            docker("cp", path, f"{container}:{work}/{path.name}")
    settings = {"PGPASSFILE": str(work / "pgpass"), "PGSSLMODE": "verify-full",
                "PGSSLROOTCERT": str(work / "ca.crt"), "PGCONNECT_TIMEOUT": "5"}

    def tool(name, *args, stdin=None):
        role, db = ("backup", "postgres") if name == "pg_dump" else ("restorer", "rehearsal")
        options = ["--host=127.0.0.1", f"--port={client_port}", "--no-password",
                   f"--username={role}", f"--dbname={db}", *args]
        if container:
            flags = [flag for k, v in settings.items() for flag in ("-e", f"{k}={v}")]
            return docker("exec", "-i", *flags, container, name, *options, stdin=stdin)
        env = {k: v for k, v in os.environ.items() if not k.startswith("PG")}
        return subprocess.run([bindir / name, *options], env={**env, **settings}, input=stdin,
                              capture_output=True, check=True, text=True, timeout=60).stdout.strip()

    target = directory / "rehearsal.url"
    target.write_text(source.read_text().replace("/postgres?", "/rehearsal?"))
    target.chmod(0o600)
    assert "/rehearsal?" in target.read_text()

    def db(path):
        return ["--postgres-url-file", path, "--production", "true"]

    def verify(expected):
        result = subprocess.run([binary, *db(target), "db", "verify"], env={}, timeout=30, capture_output=True)
        assert (result.returncode == 0) == expected
        if expected:
            assert json.loads(result.stdout)["status"] == "current"

    boot = subprocess.run([binary, *db(source), "bootstrap"], capture_output=True, check=True,
                          env={"COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}, timeout=30)
    owner = json.loads(boot.stdout)["credential"]["Token"]
    with serve(binary, directory, db(source)) as server:
        post = server.post
        workspace = post(owner, "workspaces/create", name="drill")["workspace"]["id"]
        cid = post(owner, "contexts/create", create_context={"workspace_id": workspace,
                                                             "name": "recovery"})["context"]["id"]
        person = post(owner, "contexts/assign", context_id=cid, name="observer",
                      role="observer", ttl_seconds=600)
        observer = person["token"]
        note = {"body": "before snapshot", "dedupe_key": "first"}
        # The second daemon has its own pool and listener. A forged hint
        # must never deliver data or complete an empty wait.
        with serve(binary, directory, db(source)) as peer, ThreadPoolExecutor(2) as pool:
            def listen():
                return sql("""SELECT pid FROM pg_stat_activity WHERE usename='reader'
                        AND state='idle' AND query LIKE 'LISTEN%comitia_changes_v1%'""")

            waiting = pool.submit(peer.post, observer, "messages/wait", context_id=cid,
                                  after=0, timeout_seconds=8)
            deadline = time.monotonic() + 5
            while not (pid := listen()) and time.monotonic() < deadline:
                time.sleep(0.05)
            assert pid.isdigit(), "expected one PostgreSQL listener"
            sql("SELECT pg_notify('comitia_changes_v1', '*')")
            time.sleep(0.1)
            assert not waiting.done()
            post(owner, "messages/append", context_id=cid, message=note)
            assert waiting.result(timeout=0.75)["messages"][0]["sequence"] == 1

            # Lose a wakeup while the listener reconnects. Access checks
            # and replay must continue, even when pg_notify is unavailable.
            waiting = pool.submit(peer.post, observer, "messages/wait", context_id=cid,
                                  after=1, timeout_seconds=8)
            sql("REVOKE EXECUTE ON FUNCTION pg_notify(text,text) FROM PUBLIC")
            try:
                assert sql(f"SELECT pg_terminate_backend({pid})") == "t"
                post(owner, "messages/append", context_id=cid,
                     message={"body": "outside", "dedupe_key": "missed"})
                assert waiting.result(timeout=3)["messages"][0]["sequence"] == 2
            finally:
                sql("GRANT EXECUTE ON FUNCTION pg_notify(text,text) TO PUBLIC")
            deadline = time.monotonic() + 6
            while not (replacement := listen()) and time.monotonic() < deadline:
                time.sleep(0.1)
            assert replacement.isdigit() and replacement != pid
            waiting = pool.submit(peer.post, observer, "messages/wait", context_id=cid,
                                  after=2, timeout_seconds=8)
            time.sleep(0.1)
            task = post(owner, "tasks/create", context_id=cid, task={"title": "drill"})["task"]["id"]
            assert waiting.result(timeout=0.75)["messages"][0]["sequence"] == 3
        print("PostgreSQL cross-replica wakeup, fallback and reconnection passed")
        post(observer, "messages/ack", context_id=cid, after=1, agent_instance="observer")
        claim = {"task_id": task, "lease_seconds": 600, "operation_id": "initial"}
        old = post(owner, "tasks/claim", **claim)["claim"]
        original = post(owner, "messages/replay", context_id=cid)["messages"]
        audit = sql("SELECT count(*) FROM comitia.audit_events")
        archive = work / "comitia.dump"
        tool("pg_dump", "--format=custom", "--no-privileges", "--schema=comitia", "--file", archive)
        # Those changes will be lost on restore. The operator must reconcile them.
        post(owner, "grants/revoke", grant_id=person["grant"]["id"])
        post(observer, "messages/replay", context_id=cid, error="forbidden")
        post(owner, "messages/append", context_id=cid, message={"body": "later", "dedupe_key": "later"})

    tool("pg_restore", "--single-transaction", "--exit-on-error", "--no-owner", "--no-privileges", archive)
    verify(False)  # No inherited source grants.
    tool("psql", "-XqAt", "-v", "ON_ERROR_STOP=1", stdin=Path("deploy/rust/grants.sql").read_text())
    verify(True)
    assert sql("SELECT count(*) FROM comitia.audit_events", "rehearsal") == audit
    assert sql("""SELECT has_schema_privilege('reader','comitia','CREATE') OR
        has_table_privilege('reader','comitia._sqlx_migrations','INSERT,UPDATE,DELETE,TRUNCATE') OR
        has_table_privilege('reader','comitia.audit_events','UPDATE,DELETE,TRUNCATE')""", "rehearsal") == "f"

    with serve(binary, directory, db(target)) as server:
        post = server.post
        assert post(observer, "messages/replay", context_id=cid)["messages"] == original
        assert post(observer, "messages/cursor", context_id=cid, agent_instance="observer")["cursor"] == 1
        post(observer, "messages/append", context_id=cid, message=note, error="forbidden")
        post(owner, "grants/revoke", grant_id=person["grant"]["id"])
        assert post(owner, "messages/append", context_id=cid, message=note)["message"] == original[0]
        fresh = post(owner, "tasks/claim", **claim)["claim"]
        assert fresh["token"] != old["token"] and fresh["task"] == old["task"]
        finish = {"task_id": task, "lease_version": old["task"]["lease_version"]}

    with serve(binary, directory, db(target)) as server:
        post = server.post
        post(observer, "messages/replay", context_id=cid, error="forbidden")
        post(owner, "tasks/complete", **finish, claim_token=old["token"], error="stale_claim")
        assert post(owner, "tasks/complete", **finish, claim_token=fresh["token"])["task"]["status"] == "completed"
        assert len(post(owner, "messages/replay", context_id=cid)["messages"]) == len(original) + 1
    assert sql("SELECT status FROM comitia.tasks") == "leased"  # No write to the source.

    # A partial restore may leave all data and the migration ledger intact.
    # Check each missing guarantee separately so one failure cannot mask another.
    sql("ALTER TABLE comitia.agents DROP CONSTRAINT agents_issuer_subject_key", "rehearsal")
    verify(False)
    sql("ALTER TABLE comitia.agents ADD UNIQUE (issuer, subject)", "rehearsal")
    verify(True)
    sql("ALTER TABLE comitia.messages DROP CONSTRAINT messages_context_id_seq_key", "rehearsal")
    verify(False)
    sql("ALTER TABLE comitia.messages ADD UNIQUE (context_id, seq)", "rehearsal")
    verify(True)
    sql("ALTER TABLE comitia.messages DROP CONSTRAINT messages_session_id_fkey", "rehearsal")
    verify(False)
    sql("ALTER TABLE comitia.messages ADD FOREIGN KEY (session_id) REFERENCES comitia.sessions(id)", "rehearsal")
    verify(True)
    sql("ALTER TABLE comitia.audit_events DROP CONSTRAINT audit_events_authentication_check", "rehearsal")
    verify(False)
    print("PostgreSQL backup, isolated restore, reconciliation and restart passed")


def exercise(directory, binary, previous, container, port, sql, bindir=None):
    passwords = {role: secrets.token_hex(32) for role in ("migrator", "reader")}
    for role, password in passwords.items():
        sql(f"CREATE ROLE {role} LOGIN PASSWORD '{password}'")
        secret = directory / role
        secret.write_text(f"postgresql://{role}:{password}@127.0.0.1:{port}/postgres?sslmode=disable")
        secret.chmod(0o600)
    sql("GRANT CREATE ON DATABASE postgres TO migrator")

    def command(action, role="migrator", fail=False, cli=None):
        result = subprocess.run(
            [*(cli or [binary]), "--postgres-url-file", directory / role, "db", action],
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

    # Production must reject plaintext, an unknown CA and the wrong name.
    secret = directory / "reader"
    url = secret.read_text().replace("sslmode=disable", "sslmode=verify-full")
    secret.write_text(url)
    production = [binary, "--production", "true"]
    command("status", "reader", fail=True, cli=production)
    enable_tls(container, directory, sql)
    command("status", "reader", fail=True, cli=production)
    trusted = url + "&sslrootcert=" + quote(str(directory / "ca.crt"))
    secret.write_text(trusted)
    assert command("status", "reader", cli=production)["status"] == "pending"
    secret.write_text(trusted.replace("127.0.0.1", "localhost"))
    command("status", "reader", fail=True, cli=production)
    secret.write_text(trusted)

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
    assert results[0]["version"] == 7 and results[0]["pending"] == 0
    assert sql("SELECT count(*) FROM comitia._sqlx_migrations") == "7"
    assert sql("SELECT to_regclass('public._sqlx_migrations') IS NULL") == "t"

    # Exercise an upgrade with existing grants. Use the actual predecessor
    # when supplied, otherwise reconstruct its schema in this disposable DB.
    if previous:
        sql("DROP SCHEMA comitia CASCADE")
        assert command("migrate", cli=[previous])["version"] == 1
    else:
        sql("""
            DROP TABLE comitia.agents, comitia.federated_presence, comitia.federated_users;
            DROP TABLE comitia.context_parents, comitia.audit_events, comitia.refs, comitia.instance_presence,
                       comitia.messages, comitia.acks, comitia.task_mutation_receipts, comitia.tasks;
            DROP TABLE comitia.context_archives, comitia.context_creators;
            DELETE FROM comitia._sqlx_migrations WHERE version>1;
        """)
    assert command("status") == {
        "backend": "postgres", "version": 1, "pending": 6, "status": "pending"
    }
    command("verify", fail=True)

    # Preserve the v1 facilitator mask without permitting guidance by itself.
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

    assert command("migrate") == results[0]
    assert sql("SELECT permissions FROM comitia.grants WHERE id='g'") == "1073741825"
    assert sql("SELECT count(*) FROM comitia.context_archives") == "0"
    if previous:
        for action in ("migrate", "status", "verify"):
            command(action, cli=[previous], fail=True)

    sql("""
        GRANT USAGE ON SCHEMA comitia TO reader;
        GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO reader;
        ALTER ROLE reader SET default_transaction_read_only = on;
    """)
    assert command("verify", "reader") == command("status", "reader") == results[0]
    command("migrate", "reader", fail=True)

    # Exercise the actual service with a separate non-DDL role. The runtime
    # cannot change migration history or rewrite successful audit records.
    sql("""
        TRUNCATE comitia.principals, comitia.workspaces CASCADE;
        ALTER ROLE reader SET default_transaction_read_only = off;
        REVOKE ALL ON ALL TABLES IN SCHEMA comitia FROM reader;
        CREATE ROLE comitia_runtime;
        GRANT comitia_runtime TO reader;
    """)
    sql(Path("deploy/rust/grants.sql").read_text())
    subprocess.run(["python3", "tests/conformance/run.py", "--binary", binary,
                    "--postgres-url-file", secret], check=True, timeout=120)
    assert int(sql("SELECT count(*) FROM comitia.audit_events")) > 5

    if bindir:
        # The export login can read the audit trail without general database access.
        password = secrets.token_hex(24)
        sql(f"""CREATE ROLE comitia_audit LOGIN PASSWORD '{password}';
            GRANT CONNECT ON DATABASE postgres TO comitia_audit;
            GRANT USAGE ON SCHEMA comitia TO comitia_audit;
            GRANT SELECT ON comitia.audit_events TO comitia_audit;""")
        service_file = directory / "audit.conf"
        service_file.write_text(f"[comitia_audit]\nhost=127.0.0.1\nport={port}\ndbname=postgres\n"
                                f"user=comitia_audit\nsslrootcert={directory}/ca.crt\npassword={password}\n")
        service_file.chmod(0o600)
        cmd = ["bash", "deploy/rust/export-audit.sh", directory]
        env = {**os.environ, "PATH": f"{bindir}:{os.environ['PATH']}", "PGSERVICEFILE": str(service_file)}
        path = Path(subprocess.check_output(cmd, env=env, text=True).strip())
        events = [json.loads(line) for line in path.read_text().splitlines()]
        assert len(events) == int(sql("SELECT count(*) FROM comitia.audit_events"))
        assert len({e["id"] for e in events}) == len(events)
        assert not path.stat().st_mode & 0o077
        assert all(set(e) == {"id", "occurred_at", "session_id", "operation", "context_id",
                              "subject_id", "authentication"} for e in events)
        sql("REVOKE SELECT ON comitia.audit_events FROM comitia_audit")
        assert subprocess.run(cmd, env=env, capture_output=True).returncode
        assert list(directory.glob("audit-*.ndjson")) == [path]

    owner = sql("SELECT id FROM comitia.principals WHERE admin LIMIT 1")
    def recover(role):
        return subprocess.run(
            [binary, "--postgres-url-file", directory / role, "recover-admin", "--principal-id", owner],
            capture_output=True, timeout=30, env={},
        ).returncode

    assert recover("migrator") == 6  # There is still a valid admin.
    sql("UPDATE comitia.sessions SET revoked_at=now()")
    assert recover("reader") == 4  # Runtime role cannot use offline recovery.
    assert recover("migrator") == 0
    assert recover("migrator") == 6
    assert sql("SELECT count(*) FROM comitia.audit_events WHERE operation='recover-admin'") == "1"

    sql("TRUNCATE comitia.principals, comitia.workspaces CASCADE")
    subprocess.run(["python3", "tests/conformance/identity.py", "--binary", binary,
                    "--postgres-url-file", secret], check=True, timeout=90)
    sql("TRUNCATE comitia.principals, comitia.workspaces CASCADE")
    recovery(directory, binary, container, port, sql, bindir, secret)
    sql("TRUNCATE comitia.principals, comitia.workspaces CASCADE")
    subprocess.run(["python3", "tests/conformance/run.py", "--binary", binary,
                    "--postgres-url-file", secret, "--import-v1"],
                   check=True, timeout=120)
    def rejected():
        for action in ("status", "verify", "migrate"):
            command(action, fail=True)

    history = "comitia._sqlx_migrations"
    for change, restore in [
        ("success = false", "success = true"),
        ("version = 9999 WHERE version = 2", "version = 2 WHERE version = 9999"),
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, help="trusted comitia-rs alpha.1 binary")
    parser.add_argument("--pg-bin", type=Path, help="directory with initdb, pg_ctl, psql, pg_dump and pg_restore")
    args = parser.parse_args()
    subprocess.run(["cargo", "build", "--locked", "-p", "comitia-cli"], check=True)
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1"])
    binary = Path(json.loads(metadata)["target_directory"]) / "debug" / "comitia-rs"
    with tempfile.TemporaryDirectory() as temp:
        directory = Path(temp)
        with cluster(directory, args.pg_bin) as connection:
            exercise(directory, binary, args.previous, *connection, bindir=args.pg_bin)
    print("PostgreSQL migration checks passed")


if __name__ == "__main__":
    main()

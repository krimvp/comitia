"""Rehearse a Rust SQLite upgrade, rollback fence and offline admin recovery."""
import argparse
import json
from pathlib import Path
import secrets
import sqlite3
import subprocess
from tempfile import TemporaryDirectory


def exercise(directory, binary, previous):
    database = directory / "rust.db"

    def run(*args, cli=binary, fail=None, token=None, body=None, bootstrap=False):
        env = {}
        if bootstrap:
            env["COMITIA_BOOTSTRAP_CREDENTIAL"] = secrets.token_hex(32)
        if token:
            env["COMITIA_CREDENTIAL"] = token
        result = subprocess.run([cli, "--db", database, *args], env=env, capture_output=True,
                                input=json.dumps(body), text=True, timeout=30)
        if fail:
            assert result.returncode and not result.stdout
            if fail > 0:
                assert result.returncode == fail, result.stderr
        else:
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout)

    owner = run("bootstrap", cli=previous or binary, bootstrap=True)
    if not previous:
        # Reconstruct the prior release in this private, disposable database.
        with sqlite3.connect(database) as db:
            db.executescript("DROP TABLE agents; DELETE FROM _sqlx_migrations WHERE version=7;")
    assert run("db", "status")["pending"] >= 1
    run("db", "verify", fail=-1)
    run("db", "migrate")
    if previous:
        run("db", "verify", cli=previous, fail=-1)
    assert run("db", "verify")["verified"]
    assert run("db", "migrate")["pending"] == 0
    key = owner["credential"]["Token"]
    pid = owner["principal"]["ID"]

    def call(route, token=key, fail=None, **body):
        return run("call", route, token=token, body=body, fail=fail)

    recovery = ("recover-admin", "--principal-id", pid)
    run(*recovery, fail=6)
    run(*recovery, "--server-url", "http://127.0.0.1:8390", fail=-1)
    other = call("principals/create", name="ordinary")["principal"]["id"]
    call("sessions/mint", principal_id=pid, ttl_seconds=31_536_001, fail=2)
    with sqlite3.connect(database) as db:
        db.execute("UPDATE sessions SET revoked_at=created_at")
    call("audit/list", fail=3)
    run("recover-admin", "--principal-id", other, fail=4)
    temporary = run(*recovery)["credential"]
    run(*recovery, fail=6)
    events = call("audit/list", token=temporary["token"])["events"]
    assert events[-1]["operation"] == "recover-admin"
    assert events[-1]["subject_id"] == pid
    assert events[-1]["session_id"] == temporary["session"]["id"]
    assert temporary["token"] not in json.dumps(events)
    assert call("contexts/list", token=temporary["token"])["contexts"] == []
    call("audit/list", fail=3)
    rotated = call("sessions/mint", token=temporary["token"], principal_id=pid, ttl_seconds=3600)
    call("audit/list", token=rotated["credential"]["token"])
    print("Rust SQLite verification, rotation and offline recovery passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--previous", type=Path, help="previous binary with pending migrations")
    args = parser.parse_args()
    with TemporaryDirectory() as work:
        exercise(Path(work), args.binary, args.previous)

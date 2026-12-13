"""Cross-check the Rust reader on real Go SQLite snapshots. Uses only disposable state."""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import secrets
import sqlite3
import subprocess
import tempfile


def contract(db):
    with closing(sqlite3.connect(db)) as conn:
        return {
            "schema": [row[0] for row in conn.execute(
                "SELECT sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY name")],
            "generations": [row[0] for row in conn.execute(
                "SELECT generation FROM comitia_generations ORDER BY generation")],
        }


def exercise(go, rust, root):
    db = root / "Go snapshot.db"
    env = {"HOME": str(root), "COMITIA_DB": str(db),
           "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}
    owner = subprocess.check_output([go, "bootstrap", "--name", "owner", "--ttl", "1h"],
                                    env=env, timeout=15)
    env = {"HOME": str(root), "COMITIA_DB": str(db),
           "COMITIA_CREDENTIAL": json.loads(owner)["credential"]["Token"]}

    def create(*args):
        return json.loads(subprocess.check_output([go, *args], env=env, timeout=15))

    workspace = create("workspace-create", "--name", "test")["ID"]
    context = create("context-create", "--workspace-id", workspace, "--name", "private")["ID"]
    create("send", "--context-id", context, "--dedupe-key", "one", "--body", "sensitive-body")

    baseline = Path(__file__).resolve().parents[2] / "crates/comitia-sqlite/go-v1.json"
    if contract(db) != json.loads(baseline.read_text()):
        raise AssertionError("Go SQLite contract changed. Review the reader before updating go-v1.json")

    def snapshot():
        return {f.name: hashlib.sha256(f.read_bytes()).digest() for f in root.iterdir()
                if f.is_file()}

    def check(command, success):
        before = snapshot()
        result = subprocess.run([rust, "--sqlite-path", db, *command.split()],
                                capture_output=True, timeout=15, env={"HOME": str(root)})
        if before != snapshot():
            raise AssertionError("inspection changed the snapshot or created sidecars")
        for private in [b"sensitive-body", env["COMITIA_CREDENTIAL"].encode(), bytes(db)]:
            if private in result.stdout + result.stderr:
                raise AssertionError("private data in diagnostic output")
        if (result.returncode == 0) != success:
            raise AssertionError(f"unexpected {command} exit {result.returncode}")
        if success:
            data = json.loads(result.stdout)
            status = data["database"] if command == "doctor" else data
            expected = {"backend": "sqlite", "verified": command != "db status", "schema_version": 1}
            if status != expected:
                raise AssertionError("unexpected snapshot result")

    check("db status", True)
    check("db verify", True)
    check("doctor", True)
    check("db migrate", False)
    sidecar = Path(str(db) + "-wal")
    sidecar.touch()
    check("db status", False)
    sidecar.unlink()
    original = db.read_bytes()
    for mutation in [
        "PRAGMA user_version=0",
        "PRAGMA user_version=2",
        "DROP TRIGGER comitia_message_repair_enqueue",
        "DELETE FROM comitia_generations",
        "INSERT INTO comitia_message_repairs SELECT id FROM messages",
        "UPDATE messages SET session_id='missing'",
    ]:
        db.write_bytes(original)
        conn = sqlite3.connect(db)
        try:
            conn.execute("PRAGMA foreign_keys=OFF")
            conn.execute(mutation)
            conn.commit()
        finally:
            conn.close()
        check("db verify", False)
    for table in ("sessions", "grants"):
        db.write_bytes(original)
        with closing(sqlite3.connect(db)) as conn:
            conn.execute(f"UPDATE {table} SET revoked_at=''")
            conn.commit()
        target = root / "rejected.db"
        before = snapshot()
        result = subprocess.run([rust, "--db", target, "db", "import-sqlite", "--source", db],
                                env={"HOME": str(root)}, capture_output=True, timeout=15)
        if result.returncode == 0 or target.exists() or before != snapshot():
            raise AssertionError(f"malformed revocation in {table} was not rejected cleanly")
    print("Go SQLite snapshot, version, schema, repair, integrity and read-only checks passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--go", required=True, type=Path)
    parser.add_argument("--rust", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        exercise(args.go.resolve(), args.rust.resolve(), Path(directory))

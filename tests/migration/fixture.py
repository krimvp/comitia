"""Reconstitute a captured v1 conversation with fresh test-only secrets and deadlines."""

from contextlib import closing
from datetime import datetime, timezone, timedelta
import hashlib
import json
from pathlib import Path
import re
import secrets
import sqlite3


def snapshot_v1(path):
    directory = Path(__file__).resolve().parent
    schema = json.loads((directory.parents[1] / "crates/comitia-sqlite/legacy-v1.json").read_text())
    data = (directory / "v1-data.json").read_text()
    # Shift absolute times together, including timestamps embedded in serialized receipts.
    start = datetime.now(timezone.utc).replace(microsecond=0) - timedelta(seconds=2)
    dates = {}
    for delta in [timedelta(days=1), timedelta(minutes=10), timedelta(minutes=5), timedelta()]:
        before = datetime(2026, 12, 13, 12, 26, 7, tzinfo=timezone.utc) + delta
        dates[before.isoformat()[:19]] = (start + delta).isoformat()[:19]
    data = re.sub("|".join(map(re.escape, dates)), lambda match: dates[match[0]], data)
    state = json.loads(data)
    scenario, tables = state["scenario"], state["tables"]
    for row in tables["sessions"]:
        key = "human" if row["id"] == scenario["session"] else "owner"
        scenario[key] = "ct_" + secrets.token_hex(32)
        row["token_hash"] = hashlib.sha256(scenario[key].encode()).hexdigest()
    lease = "ct_" + secrets.token_hex(32)
    scenario["old"]["token"] = lease
    task = tables["tasks"][0]
    task["lease_token_hash"] = hashlib.sha256(lease.encode()).hexdigest()
    for key in ["created_at", "updated_at", "lease_expires_at"]:
        scenario["old"]["task"][key] = task[key]
    path.touch(exist_ok=False, mode=0o600)
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("PRAGMA user_version=1")
        for sql in schema["schema"]:
            if sql.startswith("CREATE TABLE"):
                db.execute(sql)
        for table, rows in tables.items():
            for record in rows:
                columns = ",".join(record)
                parameters = ",".join("?" * len(record))
                db.execute(f"INSERT INTO {table} ({columns}) VALUES ({parameters})", tuple(record.values()))
        for sql in schema["schema"]:
            if not sql.startswith("CREATE TABLE"):
                db.execute(sql)
    return scenario

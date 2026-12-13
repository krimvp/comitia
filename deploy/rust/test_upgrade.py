"""Offline guards and an optional PostgreSQL rehearsal on loopback only."""
import argparse
import fcntl
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import bundle
import upgrade

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
PG_BIN = BINARY = None


class Upgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.settings = self.root / "settings"
        self.settings.mkdir(mode=0o700)
        self.backups = self.root / "backups"
        self.backups.mkdir(mode=0o700)
        self.write_urls(5432)

    def write_urls(self, port, sql=None):
        for role in upgrade.ROLES:
            secret = secrets.token_hex(24)
            if sql:
                sql(f"ALTER ROLE comitia_{role} PASSWORD '{secret}'")
            path = self.settings / f"{role}.url"
            path.write_text(f"postgresql://comitia_{role}:{secret}@127.0.0.1:{port}/postgres"
                            f"?sslmode=verify-full&sslrootcert={self.root}/ca.crt")
            path.chmod(0o600)

    def test_refuse_drift_and_insecure_inputs(self):
        path = self.settings / "backup.url"
        original = path.read_text()
        for before, after in (("5432", "5433"), ("verify-full", "require"),
                              ("comitia_backup", "comitia_runtime"), ("/postgres?", "/other?")):
            path.write_text(original.replace(before, after))
            with self.assertRaises(upgrade.Refused):
                upgrade.connections(self.settings, self.root)
        path.write_text(original)
        path.chmod(0o644)
        with self.assertRaises(upgrade.Refused):
            upgrade.connections(self.settings, self.root)

    def test_abort_if_database_not_idle(self):
        for output in ["f", "", "unexpected"]:
            with patch.object(upgrade, "psql", return_value=output), self.assertRaises(upgrade.Refused):
                upgrade.require_idle({})

    def test_release_root_and_shared_lock(self):
        version = tomllib.loads((REPO / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        args = argparse.Namespace(version=version, root=self.root / "link")
        args.root.symlink_to(self.root)
        with self.assertRaises(upgrade.Refused):
            upgrade.upgrade(args, None)
        args.root = self.root
        self.root.chmod(0o770)
        with self.assertRaises(upgrade.Refused):
            upgrade.upgrade(args, None)
        self.root.chmod(0o700)

        def verify_lock(*_):
            with (self.root / ".lock").open("a") as other, self.assertRaises(BlockingIOError):
                fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)

        with patch.object(upgrade, "locked_upgrade", side_effect=verify_lock) as guarded:
            upgrade.upgrade(args, None)
            guarded.assert_called_once()

    def test_guarded_migration(self):
        if not PG_BIN or not BINARY:
            self.skipTest("set --pg-bin and --binary for a disposable database")
        pg = runpy.run_path(REPO / "crates/comitia-postgres/test_postgres.py")
        version = tomllib.loads((REPO / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        key, public = self.root / "key", self.root / "pub"
        subprocess.run(["openssl", "genrsa", "-out", key, "2048"], check=True)
        subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", public], check=True)
        bundle.bundle(BINARY, self.root / "bundle", key)
        shared = ["--root", self.root, "--version", version]
        subprocess.run([sys.executable, HERE / "release.py", *shared, "stage",
                        "--bundle", self.root / "bundle", "--trusted-key", public], check=True)
        cmd = [sys.executable, HERE / "upgrade.py", *shared, "--trusted-key", public,
               "--backups", self.backups, "--settings", self.settings]
        env = {**os.environ, "PATH": f"{PG_BIN}:{os.environ['PATH']}"}
        with pg["cluster"](self.root, PG_BIN) as (container, port, sql):
            pg["enable_tls"](container, self.root, sql)
            sql((HERE / "roles.sql").read_text())
            sql("CREATE ROLE comitia_backup LOGIN; GRANT CONNECT ON DATABASE postgres TO comitia_backup;")
            self.write_urls(port, sql)
            subprocess.run([BINARY, "--production", "true", "--postgres-url-file",
                            self.settings / "migrator.url", "db", "migrate"], env={}, check=True)
            # Reconstruct the prior schema only in this temporary database.
            sql("""DROP TABLE comitia.federated_presence, comitia.federated_users;
                   DELETE FROM comitia._sqlx_migrations WHERE version=6;
                   GRANT USAGE ON SCHEMA comitia TO comitia_backup;
                   GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO comitia_backup;""")
            subprocess.run(cmd, check=True, env=env)
            self.assertEqual(list(self.backups.iterdir()), [])
            sql("GRANT UPDATE ON comitia.messages TO comitia_backup;")
            refused = subprocess.run([*cmd, "--apply"], capture_output=True, env=env)
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn(b"read-only backup", refused.stderr)
            sql("REVOKE UPDATE ON comitia.messages FROM comitia_backup;")
            for privilege in ("comitia_migrator", "comitia_runtime", "pg_monitor",
                              "CREATE ON SCHEMA comitia", "CREATE ON DATABASE postgres"):
                sql(f"ALTER ROLE comitia_backup NOINHERIT; GRANT {privilege} TO comitia_backup;")
                refused = subprocess.run([*cmd, "--apply"], capture_output=True, env=env)
                self.assertIn(b"read-only backup", refused.stderr)
                sql(f"REVOKE {privilege} FROM comitia_backup;")
            with subprocess.Popen([PG_BIN / "psql", "-XqAt", "-h", self.root, "-p", str(port),
                                   "-U", "postgres", "-d", "postgres"],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as pool:
                pool.stdin.write("SELECT 1;\n")
                pool.stdin.flush()
                self.assertEqual(pool.stdout.readline().strip(), "1")
                result = subprocess.run([*cmd, "--apply"], capture_output=True, env=env)
                pool.stdin.close()
                self.assertIn(b"idle primary", result.stderr)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(list(self.backups.iterdir()), [])
            # A failed backup must stop the release before the first migration.
            failed_dump = self.root / "pg_dump"
            failed_dump.write_text("#!/bin/sh\nexit 1\n")
            failed_dump.chmod(0o700)
            broken = {**env, "PATH": f"{self.root}:{env['PATH']}"}
            result = subprocess.run([*cmd, "--apply"], capture_output=True, env=broken)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(sql("SELECT max(version) FROM comitia._sqlx_migrations"), "5")
            subprocess.run([*cmd, "--apply"], check=True, env=env)
            self.assertEqual(len(list(self.backups.glob("*/comitia.dump"))), 1)
            self.assertEqual(sql("SELECT max(version) FROM comitia._sqlx_migrations"), "6")
            subprocess.run(cmd, check=True, env=env)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--pg-bin", type=Path)
    parser.add_argument("--binary", type=Path)
    options = parser.parse_args()
    PG_BIN, BINARY = options.pg_bin, options.binary
    unittest.main(argv=[sys.argv[0]], verbosity=2)

"""Portable release checks. Set COMITIA_DEPLOY_BINARY for the disposable Docker/Postgres rehearsal."""

from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import sys
import tempfile
import tomllib
import unittest

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
BINARY = os.environ.get("COMITIA_DEPLOY_BINARY")


class Deployment(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.config = self.root / "runtime.toml"

    def run_release(self, version, *args, fail=False):
        result = subprocess.run([sys.executable, HERE / "release.py", "--root", self.root,
                                 "--version", version, *args], capture_output=True, timeout=90)
        self.assertEqual(result.returncode == 0, not fail, result.stderr.decode())

    def stage(self, version, binary, fail=False, digest=None):
        checksum = digest or hashlib.sha256(binary.read_bytes()).hexdigest()
        self.run_release(version, "stage", "--binary", binary, "--sha256", checksum, fail=fail)

    def keypair(self, name):
        private, public = self.root / name, self.root / (name + ".pub")
        subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt",
                        "rsa_keygen_bits:2048", "-out", private], check=True, capture_output=True)
        subprocess.run(["openssl", "pkey", "-in", private, "-pubout", "-out", public], check=True)
        return private, public

    def test_signed_inventory(self):
        version = tomllib.loads((REPO / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        private, public = self.keypair("temporary")
        _, wrong = self.keypair("other")
        bundle = self.root / "bundle"
        marker = self.root / "ran"
        candidate = self.root / "candidate"
        candidate.write_text(f"""#!/usr/bin/python3
import sys
from pathlib import Path
Path({str(marker)!r}).touch()
if sys.argv[1:] == ['version']:
    print('{{"name":"comitia-rs","version":"{version}"}}')
else:
    print('{{"backend":"postgres","status":"current"}}')
""")
        subprocess.run([sys.executable, HERE / "bundle.py", "--signing-key", private,
                        "--binary", candidate, "--output", bundle], check=True, timeout=90)
        bom = json.loads((bundle / "sbom.cdx.json").read_bytes())
        self.assertEqual(bom["bomFormat"], "CycloneDX")
        self.assertNotIn(str(REPO), json.dumps(bom))
        app = bom["metadata"]["component"]
        self.assertEqual(app["hashes"][0]["content"], hashlib.sha256(candidate.read_bytes()).hexdigest())
        refs = {app["bom-ref"], *(c["bom-ref"] for c in bom["components"])}
        self.assertIn(f"comitia-service@{version}", refs)
        self.assertEqual(refs, {d["ref"] for d in bom["dependencies"]})
        for dep in bom["dependencies"]:
            self.assertTrue(set(dep["dependsOn"]) <= refs)
        stage = ["stage", "--bundle", bundle]
        signed = [*stage, "--trusted-key", public]
        self.run_release(version, *stage, fail=True)
        self.run_release(version, *stage, "--trusted-key", wrong, fail=True)
        self.run_release(version, *signed, "--sha256", "0" * 64, fail=True)
        self.run_release("9.9.9", *signed, fail=True)
        for name in ("comitia-rs", "sbom.cdx.json", "manifest.json", "manifest.sig"):
            path = bundle / name
            original = path.read_bytes()
            path.write_bytes(bytes([original[0] ^ 1]) + original[1:] if name == "manifest.sig" else original + b" ")
            self.run_release(version, *signed, fail=True)
            path.write_bytes(original)
        self.assertFalse(marker.exists())
        self.run_release(version, *signed)
        self.assertTrue(marker.exists())
        activate = ["activate", "--config", self.config]
        self.run_release(version, *activate, fail=True)
        self.run_release(version, *activate, "--trusted-key", public)
        marker.unlink()
        sbom = self.root / version / "sbom.cdx.json"
        sbom.chmod(0o644)
        sbom.write_bytes(b"changed")
        self.run_release(version, "migrate", "--config", self.config,
                         "--trusted-key", public, fail=True)
        self.assertFalse(marker.exists())

    def test_digest_drift_and_rollback(self):
        first, second = "0.1.0-alpha.3", "0.1.0-alpha.4"
        candidate = self.root / "candidate"
        current = self.root / "current"
        activate = ["activate", "--config", self.config]
        for version in (first, second):
            candidate.write_text(f"""#!/usr/bin/python3
import sys
from pathlib import Path
if sys.argv[1:] == ['version']:
    print('{{"name":"comitia-rs","version":"{version}"}}')
elif sys.argv[-2:] == ['config', 'validate']:
    print('{{"valid":true}}')
elif sys.argv[-2:] == ['db', 'verify'] and Path(sys.argv[2]).read_text() == 'compatible':
    print('{{"backend":"postgres","status":"current"}}')
else:
    sys.exit(1)
""")
            self.stage(version, candidate, fail=True, digest="0" * 64)
            self.stage(version, candidate)
            self.stage(version, candidate, fail=True)
            self.config.write_text("compatible")
            self.run_release(version, *activate)
            self.assertEqual(os.readlink(current), version)
        self.run_release(first, *activate, fail=True)
        self.config.write_text("incompatible")
        self.run_release(first, *activate, "--allow-rollback", fail=True)
        self.assertEqual(os.readlink(current), second)
        self.config.write_text("compatible")
        self.run_release(first, *activate, "--allow-rollback")
        self.assertEqual(os.readlink(current), first)
        other = self.root / second / "comitia-rs"
        other.chmod(0o755)
        other.write_bytes(b"corrupted")
        self.run_release(second, *activate, fail=True)
        self.assertEqual(os.readlink(current), first)

    @contextmanager
    def deployed(self, https=False):
        binary = Path(BINARY).resolve()
        version = json.loads(subprocess.check_output([binary, "version"]))["version"]
        self.stage(version, binary)
        pg = runpy.run_path(REPO / "crates/comitia-postgres/test_postgres.py")
        with pg["cluster"](self.root, None, https=https) as (container, port, sql):
            pg["enable_tls"](container, self.root, sql)
            sql((HERE / "roles.sql").read_text())
            for role in ["migrator", "runtime"]:
                password = secrets.token_hex(32)
                sql(f"ALTER ROLE comitia_{role} PASSWORD '{password}'")
                url = self.root / (role + ".url")
                url.write_text(f"postgresql://comitia_{role}:{password}@127.0.0.1:{port}/postgres"
                               f"?sslmode=verify-full&sslrootcert={self.root}/ca.crt")
                url.chmod(0o600)
                (self.root / (role + ".toml")).write_text(
                    f'production = true\n[database]\nurl_file = "{url}"\n')
            self.run_release(version, "migrate", "--config", self.root / "migrator.toml")
            sql("SET ROLE comitia_migrator;\n" + (HERE / "grants.sql").read_text())
            # A schema owner can verify the database but must never run the daemon.
            self.run_release(version, "activate", "--config", self.root / "migrator.toml", fail=True)
            self.assertFalse((self.root / "current").exists())
            sql("GRANT comitia_migrator TO comitia_runtime")
            self.run_release(version, "activate", "--config", self.config, fail=True)
            sql("REVOKE comitia_migrator FROM comitia_runtime")
            for permission, table in [("UPDATE (body)", "messages"), ("DELETE", "audit_events"),
                                      ("UPDATE (issuer)", "agents"), ("INSERT", "_sqlx_migrations")]:
                sql(f"GRANT {permission} ON comitia.{table} TO comitia_runtime")
                self.run_release(version, "activate", "--config", self.config, fail=True)
                sql(f"REVOKE {permission} ON comitia.{table} FROM comitia_runtime")
            sql("REVOKE INSERT ON comitia.messages FROM comitia_runtime")
            self.run_release(version, "activate", "--config", self.config, fail=True)
            sql("GRANT INSERT ON comitia.messages TO comitia_runtime")
            self.run_release(version, "activate", "--config", self.config)
            self.run_release(version, "migrate", "--config", self.config, fail=True)
            for table, denied in [("_sqlx_migrations", "INSERT,UPDATE,DELETE,TRUNCATE"),
                                  ("audit_events", "UPDATE,DELETE,TRUNCATE"),
                                  ("agents", "UPDATE,DELETE,TRUNCATE"),
                                  ("messages", "UPDATE,DELETE,TRUNCATE")]:
                self.assertEqual(sql(f"SELECT has_table_privilege('comitia_runtime',"
                                     f"'comitia.{table}', '{denied}')"), "f")
            yield pg["docker"], container, sql

    @unittest.skipUnless(BINARY, "set COMITIA_DEPLOY_BINARY for PostgreSQL, TLS and Docker")
    def test_https_recovery(self):
        rehearsal = runpy.run_path(HERE / "https_rehearsal.py")
        with self.deployed(https=True) as backend:
            rehearsal["exercise"](self.root, *backend)

    @unittest.skipUnless(BINARY, "set COMITIA_DEPLOY_BINARY for PostgreSQL, TLS and Docker")
    def test_database_roles(self):
        with self.deployed():
            subprocess.run([sys.executable, REPO / "tests/conformance/run.py", "--binary",
                            self.root / "current/comitia-rs", "--postgres-url-file",
                            self.root / "runtime.url"], check=True, timeout=90)


if __name__ == "__main__":
    unittest.main()

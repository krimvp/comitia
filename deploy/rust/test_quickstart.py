"""Offline checks for the PostgreSQL pilot workflow. Never access a real cluster."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import quickstart as pilot


class PilotTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.umask, os.umask(0o077))
        self.root = Path(tmp.name) / "private"
        self.args = SimpleNamespace(action="prepare", directory=self.root, release="review",
                                    context="test", namespace="coordination", tls_secret=None,
                                    image="example.org/app@sha256:" + "a" * 64, storage="2Gi",
                                    storage_class="", identity_policy=None, identity_cidr=[], identity_port=443, pull_secret=[])

    def test_prepare_separates_credentials_and_verifies_names(self):
        calls = []
        original = pilot.run

        def local(*args, **kwargs):
            if args[0] == "openssl":
                return original(*args, **kwargs)
            self.assertEqual(args[0], "kubectl")
            calls.append(" ".join(args))
            return SimpleNamespace(stdout="")

        with patch.object(pilot, "run", side_effect=local):
            pilot.prepare(self.args, ["kubectl"])
        values = (self.root / "values.yaml").read_text()
        paused = (self.root / "paused.yaml").read_text()
        self.assertEqual(json.loads(paused), dict(json.loads(values), maintenance=True))
        self.assertTrue(json.loads(values)["postgresql"]["enabled"])
        self.assertIn("secret generic review-pg", calls[1])
        self.assertNotIn("database/url", calls[1])
        self.assertIn("secret generic review-runtime", calls[2])
        self.assertNotIn("tls.key", calls[2])
        self.assertIn("secret tls review-tls", calls[3])
        server = self.root / "database"
        url = (server / "url").read_text()
        self.assertIn("@review-pg.coordination.svc:5432/comitia?sslmode=verify-full", url)
        for key in ["password", "runtime", "migrator"]:
            password = (server / key).read_text()
            self.assertNotIn(password, values + paused + str(calls))
            self.assertEqual(key == "runtime", password in url)
        for path in self.root.rglob("*"):
            self.assertFalse(path.stat().st_mode & 0o077, path)
        for folder, hostname in [("database", "review-pg.coordination.svc"),
                                 ("service", "review-comitia.coordination.svc")]:
            self.assertFalse((self.root / folder / "ca.key").exists())
            subprocess.run(["openssl", "verify", "-CAfile", "ca.crt", "-verify_hostname",
                            hostname, "tls.crt"], cwd=self.root / folder,
                           check=True, stdout=subprocess.PIPE)

    def test_identity_egress_requires_policy_and_restricted_network(self):
        self.args.identity_cidr = ["192.0.2.5/32"]
        with self.assertRaisesRegex(SystemExit, "identity-policy"):
            pilot.prepare(self.args, ["kubectl"])
        self.args.identity_policy = Path(__file__)
        self.args.identity_cidr = ["0.0.0.0/0"]
        with self.assertRaisesRegex(SystemExit, "Restrict identity"):
            pilot.prepare(self.args, ["kubectl"])
        self.assertFalse(self.root.exists())

    def test_preexisting_volume_blocks_fresh_setup(self):
        with patch.object(pilot, "run", return_value=SimpleNamespace(stdout="pvc/data-review-pg-0")):
            with self.assertRaisesRegex(SystemExit, "retained data"):
                pilot.prepare(self.args, ["kubectl"])
        self.assertFalse(self.root.exists())

    def test_migrations_require_recorded_target_downtime_and_same_database(self):
        self.args.action = "migrate"
        self.root.mkdir()
        (self.root / "target.json").write_text('["test", "coordination", "review"]')
        (self.root / "database").mkdir()
        (self.root / "database/system-id").write_text("123")
        for responses, reason in [
            (["1"], "maintenance mode"),
            (["0", "pod/still-running"], "maintenance mode"),
            (["0", "", "", "456"], "identity changed"),
        ]:
            with patch.object(pilot, "run", side_effect=[SimpleNamespace(stdout=s) for s in responses]):
                with self.assertRaisesRegex(SystemExit, reason):
                    pilot.initialize(self.args, ["kubectl"])
        self.args.context = "other"
        with patch.object(pilot, "run") as run:
            with self.assertRaisesRegex(SystemExit, "original setup"):
                pilot.initialize(self.args, ["kubectl"])
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()

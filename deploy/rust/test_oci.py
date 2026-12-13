"""Offline release checks. No registry or Kubernetes connection."""
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import bundle
import oci


class Distribution(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.key = self.root / "private.pem"
        self.trust = self.root / "public.pem"
        subprocess.run(["openssl", "genrsa", "-out", self.key, "2048"], check=True)
        subprocess.run(["openssl", "pkey", "-in", self.key, "-pubout", "-out", self.trust], check=True)
        self.version = tomllib.loads((oci.REPO / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        self.revision = "a" * 40
        self.repo = "registry.example.org/team/comitia"
        self.image = self.repo + "@sha256:" + "f" * 64
        self.chart_ref = f"oci://{self.repo}/charts/comitia@sha256:" + "d" * 64
        source = oci.HERE / "helm"
        self.chart_version = oci.validate_chart(source, self.version)
        self.chart = self.root / f"comitia-{self.chart_version}.tgz"
        oci.output("helm", "package", source, "--destination", self.root)

    def signed(self, image):
        candidate = self.root / "candidate"
        candidate.write_text("test-only payload")
        bundle.bundle(candidate, self.root / "client", self.key)
        statement = oci.statement(self.root, self.revision, self.version, self.chart_version, image, self.chart_ref)
        oci.sign(self.root, statement, self.key)

    def helper(self, *args, fail=False, revision=None):
        p = subprocess.run([sys.executable, oci.HERE / "oci.py", *args, "--directory", self.root,
                            "--trusted-key", self.trust, "--revision", revision or self.revision],
                           capture_output=True, timeout=30, text=True)
        self.assertEqual(p.returncode == 0, not fail, p.stderr)
        return p.stdout

    def test_signed_render_and_tamper(self):
        self.signed(self.image)
        self.assertEqual(json.loads(self.helper("verify"))["image"], self.image)
        self.helper("verify", revision="b" * 40, fail=True)
        args = ["install", "--context", "offline", "--values", oci.HERE / "pilot.example.yaml"]
        rendered = self.helper(*args)
        self.assertIn(self.image, rendered)
        self.assertNotIn("REPLACE_WITH_VERIFIED_DIGEST", rendered)
        for path in [self.chart, self.root / "release.json", self.root / "client" / "comitia-rs",
                     self.root / "client" / "sbom.cdx.json", self.root / "release.sig"]:
            data = path.read_bytes()
            path.write_bytes(bytes([data[0] ^ 1]) + data[1:])
            self.assertEqual(self.helper(*args, fail=True), "")
            path.write_bytes(data)

    def test_refuse_mutable_tag_even_when_signed(self):
        self.signed(self.repo + ":latest")
        self.helper("verify", fail=True)

    def test_explicit_registry_only(self):
        for name in ("team/comitia", "comitia", "team:/comitia", "ghcr.io/team/comitia:latest"):
            self.assertIsNone(re.fullmatch(oci.REGISTRY, name))
        for name in ("registry:5000/comitia", "ghcr.io/team/comitia", "example.org:443/comitia"):
            self.assertIsNotNone(re.fullmatch(oci.REGISTRY, name))

    def test_remote_matching(self):
        iid = "sha256:" + "c" * 64
        def mock_output(*cmd):
            if cmd[:2] == ("docker", "push"):
                return f"tag: digest: {self.image.split('@')[1]} size: 2048"
            if cmd[:2] == ("docker", "image"):
                return iid
            if cmd[:2] == ("helm", "pull"):
                shutil.copyfile(self.chart, Path(cmd[-1]) / self.chart.name)
            return "Digest: " + self.chart_ref.split("@")[1]

        args = [iid, self.chart, self.repo, self.version, self.chart_version]
        with patch.object(oci, "run"), patch.object(oci, "output", side_effect=mock_output):
            self.assertEqual(oci.publish(*args), (self.image, self.chart_ref))
            with self.assertRaises(ValueError):
                oci.publish("sha256:" + "0" * 64, *args[1:])
        for result in ["", "Digest: sha256:abc", f"Digest: {iid}\nDigest: {iid}"]:
            with self.assertRaises(ValueError):
                oci.parsed_digest(result)


if __name__ == "__main__":
    unittest.main()

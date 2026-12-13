"""Offline checks for provider ownership and private credential publication."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from keycloak import Keycloak
from worker import Agent, Worker


SID = "a" * 32
REQUEST = dict(session_id=SID, client_id="comitia-" + SID, issuer=Keycloak.issuer,
               generation=1, status="active", action="create", subject=None)


class WorkerTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        self.config = dict(client_id=REQUEST["client_id"], issuer=Keycloak.issuer)
        self.file = self.directory / (REQUEST["client_id"] + ".json")
        self.provider = Mock(issuer=Keycloak.issuer)
        self.provider.reconcile.return_value = ("subject", self.config)
        self.worker = Worker(self.provider, self.directory, "test")
        self.worker.call = Mock()

    def test_validate_before_contacting_provider(self):
        for change in (dict(issuer="other"), dict(session_id="../bad"), dict(client_id="foreign"),
                       dict(generation=True), dict(action="retire"), dict(subject="unexpected"),
                       dict(action="rotate", generation=2)):
            with self.assertRaises(ValueError):
                self.worker.sync({**REQUEST, **change})
        self.provider.reconcile.assert_not_called()

    def test_publish_before_sync_and_remove_on_disable(self):
        self.worker.call.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            self.worker.sync(REQUEST)
        self.assertEqual(self.file.stat().st_mode & 0o777, 0o600)
        self.assertEqual(json.loads(self.file.read_text()), self.config)
        disable = dict(REQUEST, action="disable", status="disabled", generation=2)
        self.provider.reconcile.return_value = ("subject", None)
        self.worker.call.side_effect = [{"agents": [{}, disable]}, {}]
        self.assertEqual(self.worker.poll(), 1)
        self.assertEqual(list(self.directory.iterdir()), [])
        self.worker.call.assert_called_with("sync", session_id=SID, generation=2, subject="subject")

    def test_binding_mismatch_does_not_publish(self):
        with self.assertRaises(ValueError):
            self.worker.sync(dict(REQUEST, subject="other", generation=2, action="rotate"))
        self.provider.reconcile.return_value = ("subject", dict(self.config, client_id="other"))
        with self.assertRaises(ValueError):
            self.worker.sync(REQUEST)
        self.assertFalse(self.file.exists())
        self.worker.call.assert_not_called()


class KeycloakTests(unittest.TestCase):
    def setUp(self):
        with patch.object(Path, "read_bytes", return_value=b"demo"), \
                patch.object(Path, "read_text", return_value="demo"):
            self.provider = Keycloak()
        self.provider.login = Mock()
        self.provider.lookup = Mock(return_value=[{"id": "a" * 36}])
        self.agent = Agent.parse(dict(REQUEST, action="rotate", generation=2, subject="subject"),
                                 self.provider.issuer)
        self.client = self.provider.definition(self.agent, "another installation")
        self.provider.api = Mock()

    def test_never_change_foreign_client(self):
        self.provider.api.return_value = self.client
        with self.assertRaisesRegex(ValueError, "unmanaged"):
            self.provider.reconcile(self.agent)
        self.provider.api.assert_called_once_with("/" + "a" * 36)

    def test_lost_sync_does_not_rotate_twice(self):
        # Create with the installation's ownership marker, as on first import.
        self.provider.lookup.side_effect = [[], [{"id": "a" * 36}]]
        self.provider.api.side_effect = [None, TimeoutError()]
        with self.assertRaises(TimeoutError):
            self.provider.reconcile(Agent.parse(REQUEST, self.provider.issuer))
        client = self.provider.api.call_args_list[0].args[2]
        self.provider.lookup.side_effect = None
        self.provider.api.side_effect = [client, {"id": "subject"}, {}, {}, {"value": "test"}]
        result = self.provider.reconcile(self.agent)
        self.assertEqual(self.provider.api.call_args_list[-3].args[1], "POST")
        client["enabled"] = True
        self.provider.api.reset_mock()
        self.provider.api.side_effect = [client, {"id": "subject"}, {"value": "test"}]
        self.assertEqual(self.provider.reconcile(self.agent), result)
        self.assertTrue(all(len(c.args) == 1 for c in self.provider.api.call_args_list))
        self.provider.api.side_effect = [client, {"id": "subject"}]
        with self.assertRaisesRegex(ValueError, "stale"):
            self.provider.reconcile(Agent.parse(REQUEST, self.provider.issuer))

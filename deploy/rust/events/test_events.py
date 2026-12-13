"""Live daemon, disposable private state and a simulated webhook receiver."""
import base64
import hashlib
import hmac
import http.client
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / 'tests/conformance'))
from run import serve

BINARY = Path(os.environ.get('COMITIA_BINARY', ROOT / 'target/debug/comitia-rs')).resolve()
URL = 'https://receiver.example.org/notify'
KEY = b'k' * 32


def private(path, data):
    path.write_text(data)
    path.chmod(0o600)


def delivery(key=KEY):
    return {'mode': 'webhook', 'url': URL,
            'secret': 'whsec_' + base64.b64encode(key).decode()}


def sig(key, body, headers):
    material = (headers['webhook-id'] + '.' + headers['webhook-timestamp'] + '.').encode() + body
    return 'v1,' + base64.b64encode(hmac.digest(key, material, 'sha256')).decode()


class Destination(unittest.TestCase):
    def test_require_exact_public_https_receiver(self):
        import callback
        for url in ('http://receiver.example.org/notify', URL+'?token=forbidden', URL+'#partial',
                    'https://private@receiver.example.org/', 'https://127.0.0.1/'):
            with self.assertRaises(ValueError):
                callback.destination(url)
        for ip in ('127.0.0.1', '192.0.2.1', '198.51.100.1'):
            records = [(None, None, None, None, (ip, 443))]
            with patch('socket.getaddrinfo', return_value=records), patch('socket.socket') as dial:
                with self.assertRaises(OSError):
                    callback.post(URL, b'{}', {})
                dial.assert_not_called()


    def test_signed_challenge_and_notification_over_tls(self):
        import callback
        requests = []

        class Receiver(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                raw = self.rfile.read(int(self.headers['content-length']))
                requests.append((self.path, raw, self.headers))
                self.send_response(200)
                self.end_headers()
                self.wfile.write(json.dumps({'challenge': json.loads(raw).get('challenge')}).encode())

        work = Path(self.enterContext(tempfile.TemporaryDirectory()))
        cert = work / 'cert.pem'
        key = work / 'key.pem'
        subprocess.run(['openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-x509',
                        '-subj', '/CN=receiver.example.org', '-addext', 'subjectAltName=DNS:receiver.example.org',
                        '-days', '1', '-out', cert, '-keyout', key], check=True, capture_output=True)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        server = self.enterContext(http.server.HTTPServer(('127.0.0.1', 0), Receiver))
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, kwargs={'poll_interval': .02})
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        # Keep hostname verification intact while routing this test to our private socket.
        records = [(None, None, None, None, server.server_address)]
        trust = ssl.create_default_context(cafile=str(cert))
        with (patch('socket.getaddrinfo', return_value=records) as resolve,
              patch('callback.public', return_value=True),
              patch('callback.ssl.create_default_context', return_value=trust)):
            self.assertIsNone(callback.verify(URL, 'sub_1', KEY))
            self.assertEqual(callback.deliver(URL, 'sub_1', {'eventId': 'evt_1'}, [KEY])[0], 200)
            self.assertEqual(resolve.call_count, 2)
            resolve.assert_called_with('receiver.example.org', 443, socket.AF_INET, socket.SOCK_STREAM)
        self.assertEqual(len(requests), 2)
        for path, body, headers in requests:
            self.assertEqual(headers['Host'], 'receiver.example.org')
            self.assertEqual(path, '/notify')
            self.assertEqual(headers['webhook-signature'], sig(KEY, body, headers))
            self.assertEqual(headers['X-MCP-Subscription-Id'], 'sub_1')


class Events(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        home = Path(tmp.name)
        db = ['--db', 'fixture.db']
        boot = subprocess.run([BINARY, *db, 'bootstrap', '--name', 'owner'], cwd=home,
                              env={'HOME': tmp.name, 'COMITIA_BOOTSTRAP_CREDENTIAL': secrets.token_hex(32)},
                              check=True, capture_output=True, timeout=15)
        self.owner = json.loads(boot.stdout)['credential']['Token']
        self.server = self.enterContext(serve(BINARY, tmp.name, db))
        ws = self.server.post(self.owner, 'workspaces/create', name='ws')['workspace']['id']
        self.cid = self.server.post(self.owner, 'contexts/create', create_context={
            'workspace_id': ws, 'name': 'work'})['context']['id']
        reader = self.server.post(self.owner, 'contexts/assign', context_id=self.cid, name='viewer',
                                  role='observer', ttl_seconds=600)
        self.sid = self.server.post(reader['token'], 'contexts/access', context_id=self.cid)['session_id']
        self.key = secrets.token_hex(32)
        self.root = home / 'events'
        self.root.mkdir(mode=0o700)
        private(self.root / 'observer.token', json.dumps(reader))
        private(self.root / 'client.token', self.key)
        private(self.root / 'events.toml', f'context_id="{self.cid}"\ncallback="{URL}"\ndaemon_port={self.server.port}\n')
        self.params = dict(name='message.created', arguments={'context_id': self.cid}, delivery=delivery())
        self.received = []
        self.status = 200
        import events
        self.events = events
        self.enterContext(patch('events.callback.post', self.receiver))
        self.start()

    def start(self):
        self.adapter = self.events.Adapter(self.root)
        self.addCleanup(self.adapter.close)
        http = self.enterContext(self.events.endpoint(self.adapter, 0))
        self.port = http.server_port
        thread = threading.Thread(target=http.serve_forever, kwargs={'poll_interval': .02})
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(http.shutdown)

    def receiver(self, url, body, headers):
        self.assertEqual(url, URL)
        item = json.loads(body)
        self.received.append((item, headers))
        if item.get('type') == 'verification':
            return self.status, json.dumps({'challenge': item['challenge']}).encode()
        self.assertIn(sig(KEY, body, headers), headers['webhook-signature'])
        self.assertEqual(item['eventId'], headers['webhook-id'])
        return self.status, b''

    def append(self):
        return self.server.post(self.owner, 'messages/append', context_id=self.cid,
                                message={'dedupe_key': secrets.token_hex(6), 'body': 'private note'})['message']

    def request(self, method, params=None, *, status=200, token=None, extra=None):
        headers = {'Authorization': 'Bearer ' + (token or self.key), 'Content-Type': 'application/json',
                   'Accept': 'application/json, text/event-stream', **(extra or {})}
        conn = http.client.HTTPConnection('127.0.0.1', self.port, timeout=5)
        try:
            conn.request('POST', '/mcp', json.dumps({'jsonrpc': '2.0', 'id': 1,
                         'method': method, 'params': params or {}}), headers)
            reply = conn.getresponse()
            self.assertEqual(reply.status, status)
            return json.loads(reply.read()) if status == 200 else {}
        finally:
            conn.close()

    def subscribe(self, **args):
        return self.request('events/subscribe', self.params | args)['result']

    def test_modern_requests(self):
        headers = {'MCP-Protocol-Version': '2026-07-28', 'MCP-Method': 'server/discover'}
        params = {'_meta': {'io.modelcontextprotocol/protocolVersion': '2026-07-28',
                            'io.modelcontextprotocol/clientCapabilities': {}}}
        discovery = self.request('server/discover', params, extra=headers)['result']
        self.assertIn('events', discovery['capabilities'])
        self.assertEqual(discovery['resultType'], 'complete')
        self.request('events/subscribe', self.params | params, extra=headers, status=400)
        headers['MCP-Method'] = 'events/subscribe'
        self.request('events/subscribe', self.params, extra=headers, status=400)
        self.assertFalse(self.received)
        result = self.request('events/subscribe', self.params | params, extra=headers)['result']
        self.assertEqual(result['cursor'], '0')
        self.assertEqual(result['resultType'], 'complete')

    def test_renewal_gap(self):
        post = self.server.post
        task = post(self.owner, 'tasks/create', context_id=self.cid, task={'title':'test'})['task']
        claim = post(self.owner, 'tasks/claim', task_id=task['id'], lease_seconds=60)['claim']
        self.subscribe()
        post(self.owner, 'tasks/renew', task_id=task['id'], lease_version=1, claim_token=claim['token'])
        msg = self.append()
        self.adapter.step(0)
        self.assertEqual(self.received[-1][0]['data']['message_id'], msg['id'])

    def test_round_trip(self):
        self.request('initialize', token='bad', status=401)
        self.request('events/list', extra={'Origin': 'https://evil.example.org'}, status=403)
        init = self.request('initialize', {'protocolVersion': '2025-06-18'})['result']
        self.assertIn('events', init['capabilities'])
        self.assertEqual(self.request('events/list')['result']['events'][0]['name'], 'message.created')
        self.append()
        sub = self.subscribe()
        self.assertEqual(sub['cursor'], '1')
        self.assertEqual(self.subscribe()['id'], sub['id'])
        self.assertEqual(len(self.received), 1)
        msg = self.append()
        self.adapter.step(0)
        event, headers = self.received[-1]
        self.assertEqual(headers['X-MCP-Subscription-Id'], sub['id'])
        self.assertEqual(event['data']['message_id'], msg['id'])
        self.assertNotIn('private note', str(event))
        self.assertEqual(event['cursor'], '2')
        tool = self.request('tools/call', {'name': 'get_message', 'arguments': {
            'context_id': self.cid, 'message_id': msg['id']}})
        self.assertIn('private note', tool['result']['content'][0]['text'])
        self.adapter.close()
        self.start()
        self.adapter.step(0)
        self.assertEqual(len(self.received), 2)
        self.append()
        self.adapter.step(0)
        self.assertEqual(self.received[-1][0]['cursor'], '3')
        self.server.post(self.owner, 'sessions/revoke', session_id=self.sid)
        self.append()
        self.adapter.step(0)
        self.assertEqual(len(self.received), 3)
        self.assertIsNone(self.adapter.active())

    def test_no_late_callback_after_unsubscribe(self):
        self.subscribe()
        waiting = threading.Event()
        resume = threading.Event()
        upstream = self.adapter.call

        def delayed(route, **kw):
            result = upstream(route, **kw)
            if route == 'messages/wait':
                waiting.set()
                resume.wait(2)
            return result

        self.append()
        with patch.object(self.adapter, 'call', delayed):
            thread = threading.Thread(target=self.adapter.step)
            thread.start()
            self.assertTrue(waiting.wait(2))
            self.request('events/unsubscribe', self.params)
            resume.set()
            thread.join(3)
            self.assertFalse(thread.is_alive())
        self.assertEqual(len(self.received), 1)

    def test_refusals(self):
        for args in [{'arguments': {'context_id': 'a' * 32}},
                     {'delivery': delivery() | {'url': URL + '/extra'}},
                     {'delivery': delivery(b'short')}, {'cursor': 'bogus'}, {'ttlMs': True}]:
            self.assertIn('error', self.request('events/subscribe', self.params | args))
        self.assertFalse(self.received)
        with patch('events.callback.post', return_value=(200, b'{"challenge":"wrong"}')):
            failure = self.request('events/subscribe', self.params)
        self.assertEqual(failure['error']['code'], -32015)
        self.assertIsNone(self.adapter.active())

    def test_retry_rotation_and_unsubscribe(self):
        self.subscribe()
        self.append()
        self.status = 503
        self.adapter.step(0)
        self.assertEqual(self.subscribe()['cursor'], '0')
        attempted = self.received[-1][0]
        self.status = 204
        self.adapter.step(0)
        self.assertEqual(self.received[-1][0], attempted)
        self.assertEqual(len(self.received), 3)
        self.assertEqual(self.subscribe()['cursor'], '1')
        self.status = 200
        self.subscribe(delivery=delivery(b'm' * 32))
        self.append()
        self.adapter.step(0)
        event, headers = self.received[-1]
        self.assertEqual(len(headers['webhook-signature'].split()), 2)
        self.assertEqual(event['cursor'], '2')
        args = self.params | {'delivery': {'mode': 'webhook', 'url': URL}}
        for _ in range(2):
            self.assertEqual(self.request('events/unsubscribe', args)['result'], {})
        self.assertIsNone(self.adapter.active())

    def test_replay_expiry_and_non_retryable_delivery(self):
        self.append()
        self.assertTrue(self.subscribe(cursor='0', maxAgeMs=0, ttlMs=150)['truncated'])
        time.sleep(.16)
        self.assertIsNone(self.adapter.active())
        self.subscribe(cursor='0')
        for position, status in enumerate([410, 413], start=1):
            self.status = status
            self.adapter.step(0)
            self.assertEqual(self.adapter.active()['position'], position)
            self.assertEqual(self.adapter.active()['attempts'], 0)
            self.append()
        self.status = 200
        self.adapter.step(0)
        self.assertEqual(self.adapter.active()['position'], 3)


if __name__ == '__main__':
    unittest.main()

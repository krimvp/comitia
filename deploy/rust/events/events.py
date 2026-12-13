"""Standalone, single-observer MCP Events endpoint. Bind only to daemon loopback."""
import argparse
import base64
import datetime as dt
import fcntl
import hashlib
import hmac
import http.client
import http.server
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import sys
import threading
import time
import tomllib

import callback

EVENT = 'message.created'
MODERN = '2026-07-28'
VERSION = 'io.modelcontextprotocol/protocolVersion'
CAPABILITIES = 'io.modelcontextprotocol/clientCapabilities'
SERVER = {'name': 'comitia-events', 'version': '1'}
VERSIONS = ('2025-03-26', '2025-06-18', '2025-11-25')
NETWORK = (OSError, http.client.HTTPException)


class Refused(Exception):
    """The upstream service no longer permits access."""


class Invalid(Exception):
    def __init__(self, code=-32602, reason=None):
        self.code, self.reason = code, reason


def private(path, directory=False):
    mode = path.lstat()
    kind = stat.S_ISDIR if directory else stat.S_ISREG
    if mode.st_uid != os.getuid() or mode.st_mode & 0o077 or not kind(mode.st_mode):
        raise ValueError


def token(root, name):
    file = root / name
    private(file)
    raw = file.read_text().strip()
    if name == 'observer.token' and raw.startswith('{'):
        raw = json.loads(raw, object_pairs_hook=distinct)['token']
    if not re.fullmatch(r'[!-~]{32,4096}', raw):
        raise ValueError
    return raw


def schema(**fields):
    return {'type': 'object', 'properties': fields, 'required': list(fields), 'additionalProperties': False}


def milliseconds():
    return time.time_ns() // 1_000_000


def instant(epoch):
    return dt.datetime.fromtimestamp(epoch / 1000, dt.UTC).isoformat(timespec='milliseconds')


class Adapter:
    def __init__(self, root):
        private(root, directory=True)
        private(root / 'events.toml')
        config = tomllib.loads((root / 'events.toml').read_text())
        self.cid = config['context_id']
        self.url = config['callback']
        self.port = config['daemon_port']
        if (set(config) != {'context_id', 'callback', 'daemon_port'}
                or not re.fullmatch('[a-f0-9]{32}', self.cid)
                or type(self.port) is not int or not 1 <= self.port <= 65535):
            raise ValueError
        callback.destination(self.url)
        self.observer = token(root, 'observer.token')
        self.client = token(root, 'client.token')
        if self.observer == self.client:
            raise ValueError
        self.session = self.access()
        self.call('contexts/changes')  # Fail startup if the daemon lacks sequence snapshots.
        identity = [self.session, self.url, EVENT, self.cid]
        self.id = 'sub_' + hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        self.lock = threading.RLock()
        self.wake = threading.Event()
        self.guard = os.open(root / '.lock', os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        fcntl.flock(self.guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        db = root / 'delivery.db'
        if not db.exists():
            db.touch(mode=0o600, exist_ok=False)
        private(db)
        self.db = sqlite3.connect(db, isolation_level=None, check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        self.db.execute('PRAGMA secure_delete=ON')
        self.db.execute('''CREATE TABLE IF NOT EXISTS subscription (
            id TEXT PRIMARY KEY, key BLOB, previous BLOB, rotate_until INTEGER,
            expires INTEGER, position INTEGER, attempts INTEGER, retry_at INTEGER,
            verified INTEGER, generation TEXT)''')
        self.db.execute('DELETE FROM subscription WHERE id<>?', (self.id,))

    def close(self):
        with self.lock:
            if self.db:
                self.db.close()
                self.db = None
                os.close(self.guard)

    def call(self, route, **params):
        conn = http.client.HTTPConnection('127.0.0.1', self.port, timeout=20)
        try:
            conn.request('POST', '/v1/' + route, json.dumps({'context_id': self.cid, **params}), {
                'Content-Type': 'application/json', 'X-Comitia-Wire': 'canonical',
                'Authorization': 'Bearer ' + self.observer})
            response = conn.getresponse()
            if response.status in (401, 403, 404):
                raise Refused
            if response.status != 200 or response.headers.get('X-Comitia-Wire') != 'canonical':
                raise OSError
            data = response.read(4 << 20)
            if len(data) >= 4 << 20:
                raise OSError
            return json.loads(data)
        finally:
            conn.close()

    def access(self):
        info = self.call('contexts/access')
        if (info['admin'] or info['can_post'] or not info['grants']
                or any(grant['role'] != 'observer' for grant in info['grants'])):
            raise Refused
        return info['session_id']

    def active(self):
        with self.lock:
            now = milliseconds()
            self.db.execute('DELETE FROM subscription WHERE expires<=?', (now,))
            self.db.execute('UPDATE subscription SET previous=NULL WHERE previous IS NOT NULL AND rotate_until<=?', (now,))
            return self.db.execute('SELECT * FROM subscription').fetchone()

    def position(self, cursor, max_age):
        tail = self.call('contexts/changes')['sequence']
        if cursor is None:
            return tail, False
        if not isinstance(cursor, str) or not re.fullmatch('0|[1-9][0-9]{0,18}', cursor):
            raise Invalid
        start = int(cursor)
        if start > tail:
            return tail, True
        # Bound initial catch-up. A client with a gap must explicitly reconcile.
        position = max(start, tail - 1000)
        if max_age is not None:
            floor = time.time() - max_age / 1000
            # Find a safe start. Limit reads even if upstream has very large messages.
            for _ in range(8):
                if position >= tail:
                    break
                messages = self.call('messages/replay', after=position, limit=128)['messages']
                for message in messages:
                    if (message['sequence'] > tail
                            or dt.datetime.fromisoformat(message['created_at']).timestamp() >= floor):
                        return position, position > start
                    position = message['sequence']
                position = min(position, tail)
            else:
                position = tail
        return position, position > start

    def change(self, params, remove):
        if params.get('name') != EVENT:
            raise Invalid(-32023)
        delivery = params.get('delivery')
        if (params.get('arguments') != {'context_id': self.cid}
                or not isinstance(delivery, dict) or delivery.get('mode') != 'webhook'
                or delivery.get('url') != self.url):
            raise Invalid
        with self.lock:
            if remove:
                self.db.execute('DELETE FROM subscription')
                self.wake.set()
                return {}
            return self.subscribe(params, delivery)

    def subscribe(self, params, delivery):
        if set(delivery) != {'mode', 'url', 'secret'}:
            raise Invalid
        secret = delivery['secret']
        if not isinstance(secret, str) or not secret.startswith('whsec_') or len(secret) > 96:
            raise Invalid
        try:
            key = base64.b64decode(secret[6:], validate=True)
        except ValueError:
            raise Invalid from None
        ttl, age = params.get('ttlMs'), params.get('maxAgeMs')
        if (not 24 <= len(key) <= 64
                or (ttl is not None and (type(ttl) is not int or ttl <= 0))
                or (age is not None and (type(age) is not int or not 0 <= age < 2**63))):
            raise Invalid
        previous = self.active()
        pos, gap = self.position(params.get('cursor'), age)
        now = milliseconds()
        verified = previous['verified'] if previous else 0
        if previous is None or now - verified >= 300_000 or previous['key'] != key:
            reason = callback.verify(self.url, self.id, key)
            if reason:
                raise Invalid(-32015, reason)
            verified = now
        if self.access() != self.session:
            raise Refused
        now = milliseconds()
        expires = now + min(ttl or 3_600_000, 3_600_000)
        old, rotate, tries, retry_at = None, 0, 0, 0
        if previous and previous['expires'] > now:
            pos, gap = previous['position'], False
            tries, retry_at = previous['attempts'], previous['retry_at']
            old, rotate = previous['previous'], previous['rotate_until']
            if previous['key'] != key:
                old, rotate = previous['key'], now + 60_000
        self.db.execute('INSERT OR REPLACE INTO subscription VALUES (?,?,?,?,?,?,?,?,?,hex(randomblob(16)))',
                        (self.id, key, old, rotate, expires, pos, tries, retry_at, verified))
        self.wake.set()
        return {'id': self.id, 'cursor': str(pos), 'truncated': gap, 'refreshBefore': instant(expires)}

    def step(self, wait=10):
        sub = self.active()
        if not sub:
            return 30
        if wait and (delay := sub['retry_at'] - milliseconds()) > 0:
            return min(delay / 1000, 30)
        # Release the lock while waiting for the next event. Never touch the
        # observer's acknowledgement cursor. Re-read after every retry.
        try:
            messages = self.call('messages/wait', after=sub['position'], limit=1, timeout_seconds=wait)['messages']
            if not messages:
                return 0
            with self.lock:
                live = self.active()
                if not live or live['generation'] != sub['generation']:
                    return 0
                message = messages[0]
                seq = message['sequence']
                # Default replay omits lease renewals. A later visible
                # record can legitimately skip their sequence numbers.
                if seq <= sub['position'] or self.access() != self.session:
                    raise Refused
                now = milliseconds()
                if sub['expires'] <= now:
                    return 0
                event = {'eventId': message['id'], 'timestamp': message['created_at'], 'name': EVENT,
                         'data': {'message_id': message['id'], 'context_id': self.cid, 'sequence': seq},
                         'cursor': str(seq)}
                keys = [sub['key']]
                if sub['previous'] and sub['rotate_until'] > now:
                    keys.append(sub['previous'])
                try:
                    status, _ = callback.deliver(self.url, self.id, event, keys)
                except NETWORK:
                    status = 503
                if 200 <= status < 300 or status in (410, 413):
                    # An explicit rejection applies only to this occurrence.
                    if status in (410, 413):
                        print('Receiver declined a delivery. Check replay requirements.', file=sys.stderr)
                    self.db.execute('UPDATE subscription SET position=?, attempts=0, retry_at=0', (seq,))
                elif (status in (408, 425, 429) or 500 <= status < 600) and sub['attempts'] < 7:
                    delay = 1000 * (2 ** sub['attempts'])
                    self.db.execute('UPDATE subscription SET attempts=attempts+1, retry_at=?',
                                    (milliseconds() + delay,))
                else:
                    self.db.execute('DELETE FROM subscription')
                    print('Webhook delivery stopped. Check the receiver and resubscribe.', file=sys.stderr)
        except Refused:
            with self.lock:
                self.db.execute('DELETE FROM subscription WHERE generation=?', (sub['generation'],))
        return 0

    def worker(self):
        while True:
            self.wake.clear()
            try:
                delay = self.step()
            except NETWORK:
                delay = 5
            self.wake.wait(delay)

    def invoke(self, method, params, modern):
        if self.access() != self.session:
            raise Refused
        support = {'capabilities': {'events': {}, 'tools': {}}, 'serverInfo': SERVER}
        if method == 'server/discover' and modern:
            return dict(support, supportedVersions=[MODERN, *reversed(VERSIONS)])
        if method == 'initialize' and not modern:
            version = params.get('protocolVersion')
            if not isinstance(version, str):
                raise Invalid
            return dict(support, protocolVersion=version if version in VERSIONS else VERSIONS[-1])
        if method == 'ping':
            return {}
        context = {'type': 'string', 'enum': [self.cid]}
        message = {'type': 'string', 'pattern': '^[0-9a-f]{32}$'}
        if method == 'events/list':
            return {'events': [{'name': EVENT, 'delivery': ['webhook'],
                    'description': 'A message or task event was recorded in the configured conversation.',
                    'inputSchema': schema(context_id=context),
                    'payloadSchema': schema(context_id=context, message_id=message, sequence={'type': 'integer'})}]}
        if method in ('events/subscribe', 'events/unsubscribe'):
            return self.change(params, method == 'events/unsubscribe')
        if method == 'tools/list':
            return {'tools': [{'name': 'get_message', 'description': 'Read one conversation message by ID.',
                               'inputSchema': schema(context_id=context, message_id=message),
                               'annotations': {'readOnlyHint': True}}]}
        if method == 'tools/call':
            args = params.get('arguments')
            if (params.get('name') != 'get_message' or not isinstance(args, dict)
                    or set(args) != {'context_id', 'message_id'} or args['context_id'] != self.cid
                    or not isinstance(args['message_id'], str)
                    or not re.fullmatch(message['pattern'], args['message_id'])):
                raise Invalid
            result = self.call('messages/get', message_id=args['message_id'])
            return {'content': [{'type': 'text', 'text': json.dumps(result)}]}
        raise Invalid(-32601)


def distinct(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError
    return result


def protocol(headers, method, params):
    version = headers.get('MCP-Protocol-Version')
    meta = params.get('_meta', {})
    if not isinstance(meta, dict):
        raise Invalid
    if VERSION in meta and (version is None or meta[VERSION] != version):
        raise Invalid(-32020)
    if version != MODERN:
        if CAPABILITIES in meta:
            raise Invalid
        return False
    if VERSION not in meta or not isinstance(meta.get(CAPABILITIES), dict):
        raise Invalid
    expected = params.get('name') if method == 'tools/call' else None
    if headers.get('MCP-Method') != method or headers.get('MCP-Name') != expected:
        raise Invalid(-32020)
    return True


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def setup(self):
        self.request.settimeout(10)
        super().setup()

    def reply(self, status, content=None):
        data = json.dumps(content, allow_nan=False).encode() if content else b''
        self.send_response(status)
        if status == 401:
            self.send_header('WWW-Authenticate', 'Bearer realm="events"')
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Connection', 'close')
        self.end_headers()
        if data:
            self.wfile.write(data)

    def do_GET(self):
        self.reply(405)

    def do_POST(self):
        adapter = self.server.adapter
        if self.path != '/mcp':
            return self.reply(404)
        if 'Origin' in self.headers:
            return self.reply(403)
        if any(len(self.headers.get_all(h, [])) > 1 for h in
               ['Authorization', 'Content-Length', 'Content-Type', 'MCP-Protocol-Version',
                'MCP-Method', 'MCP-Name']):
            return self.reply(400)
        credential = self.headers.get('Authorization', '')
        if not credential.isascii() or not hmac.compare_digest(credential, 'Bearer ' + adapter.client):
            return self.reply(401)
        length = self.headers.get('Content-Length', '')
        version = self.headers.get('MCP-Protocol-Version', VERSIONS[0])
        if (self.headers.get_content_type() != 'application/json'
                or 'Transfer-Encoding' in self.headers or 'Content-Encoding' in self.headers
                or not re.fullmatch('[1-9][0-9]{0,4}', length) or int(length) > 16384):
            return self.reply(400)
        base = {'jsonrpc': '2.0', 'id': None}
        try:
            frame = json.loads(self.rfile.read(int(length)).decode(), object_pairs_hook=distinct)
            if (not isinstance(frame, dict) or frame.get('jsonrpc') != '2.0'
                    or not isinstance(frame.get('method'), str)):
                raise Invalid(-32600)
            if 'id' not in frame:
                if frame['method'] != 'notifications/initialized' or version not in VERSIONS:
                    return self.reply(400)
                adapter.access()
                return self.reply(202)
            if type(frame['id']) not in (str, int):
                raise Invalid(-32600)
            base['id'] = frame['id']
            params = frame.get('params', {})
            if not isinstance(params, dict):
                raise Invalid
            if version not in (MODERN, *VERSIONS):
                return self.reply(400, base | {'error': {
                    'code': -32022, 'message': 'Unsupported version',
                    'data': {'supported': [MODERN, *reversed(VERSIONS)], 'requested': version}}})
            modern = protocol(self.headers, frame['method'], params)
            result = adapter.invoke(frame['method'], params, modern)
            if modern:
                if frame['method'] in ('server/discover', 'tools/list'):
                    result.update(cacheScope='private', ttlMs=0)
                result['resultType'] = 'complete'
                result['_meta'] = {'io.modelcontextprotocol/serverInfo': SERVER}
            return self.reply(200, base | {'result': result})
        except Invalid as exc:
            err = {'code': exc.code, 'message': 'Request refused'}
            if exc.reason:
                err['data'] = {'reason': exc.reason}
        except Refused:
            return self.reply(403)
        except (ValueError, RecursionError):
            err = {'code': -32700, 'message': 'Invalid JSON'}
        except NETWORK:
            return self.reply(503)
        status = 200
        if err['code'] in (-32700, -32600, -32020) or (version == MODERN and err['code'] == -32602):
            status = 400
        elif version == MODERN and err['code'] == -32601:
            status = 404
        self.reply(status, base | {'error': err})


class Server(http.server.HTTPServer):
    def handle_error(self, *args):
        # Never log HTTP headers, payloads, callback targets or credential files.
        print('Events request failed', file=sys.stderr)


def endpoint(adapter, port):
    http = Server(('127.0.0.1', port), Handler)
    http.adapter = adapter
    return http


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--port', type=int, default=8391)
    args = parser.parse_args()
    os.umask(0o077)
    adapter = Adapter(args.directory)
    with endpoint(adapter, args.port) as http:
        # Exit on worker failure so a supervisor can restart delivery.
        threading.Thread(target=http.serve_forever, daemon=True).start()
        adapter.worker()


if __name__ == '__main__':
    try:
        main()
    except KeyboardInterrupt:
        pass
    except Exception:
        raise SystemExit('Events adapter stopped. Check private settings, access and storage.') from None

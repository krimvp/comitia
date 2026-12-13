"""One HTTPS receiver. Validate its addresses on every request and pin the dial."""
import base64
import hmac
import http.client
import ipaddress
import json
import re
import secrets
import socket
import ssl
import time
from urllib.parse import urlsplit


def destination(url):
    # This profile allows one fixed hostname and an exact path, no query tokens.
    if not isinstance(url, str) or not re.fullmatch(
            r'https://(?:[a-zA-Z0-9-]+\.)+[a-zA-Z]{2,63}/[a-zA-Z0-9._~/-]{1,2048}', url):
        raise ValueError
    parsed = urlsplit(url)
    if set(parsed.path.split('/')) & {'.', '..'} or len(parsed.hostname) > 253:
        raise ValueError
    return parsed


def public(address):
    # Older Python releases classify parts of the special-purpose registry
    # and the former 6to4 relay range as global. Exclude both entire /24s.
    ip = ipaddress.IPv4Address(address)
    return (ip.is_global and not ip.is_reserved and not ip.is_multicast
            and tuple(ip.packed[:3]) not in {(192, 0, 0), (192, 88, 99)})


def post(url, body, headers):
    parsed = destination(url)
    host = parsed.hostname
    records = socket.getaddrinfo(host, 443, socket.AF_INET, socket.SOCK_STREAM)
    if not records or any(not public(addr[0]) for *_, addr in records):
        raise OSError('blocked receiver')
    connection = http.client.HTTPSConnection(host, timeout=5)
    try:
        # Attach an already verified socket. No redirects, proxies or second DNS lookup.
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as raw:
            raw.settimeout(5)
            raw.connect(records[0][-1])
            connection.sock = ssl.create_default_context().wrap_socket(raw, server_hostname=host)
            connection.request('POST', parsed.path, body, headers)
            reply = connection.getresponse()
            return reply.status, reply.read(4097) if 'verification' in headers['webhook-id'] else b''
    finally:
        connection.close()


def deliver(url, subscription, event, keys):
    body = json.dumps(event, separators=(',', ':'), allow_nan=False).encode()
    stamp = str(int(time.time()))
    name = event.get('eventId') or 'msg_verification_' + secrets.token_hex(16)
    payload = (name + '.' + stamp + '.').encode() + body
    signatures = ['v1,' + base64.b64encode(hmac.digest(k, payload, 'sha256')).decode() for k in keys]
    return post(url, body, {'Content-Type': 'application/json', 'webhook-id': name,
                            'webhook-timestamp': stamp, 'webhook-signature': ' '.join(signatures),
                            'X-MCP-Subscription-Id': subscription})


def verify(url, subscription, key):
    challenge = secrets.token_urlsafe(32)
    started = time.monotonic()
    try:
        status, response = deliver(url, subscription, {'type': 'verification', 'challenge': challenge}, [key])
        if 200 <= status < 300 and len(response) <= 4096 and time.monotonic() - started < 10:
            body = json.loads(response)
            if isinstance(body, dict) and hmac.compare_digest(challenge, body.get('challenge', '')):
                return
    except TimeoutError:
        return 'timeout'
    except ssl.SSLError:
        return 'tls_error'
    except (OSError, http.client.HTTPException):
        return 'connection_refused'
    except (ValueError, TypeError, RecursionError):
        pass
    return 'challenge_failed'

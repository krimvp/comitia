"""Wake one fixed local executable when its Comitia inbox has pending work."""
import argparse
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import ssl
import stat
import subprocess
import sys
import time
from urllib.parse import urlsplit

VERSION = "2026-07-28"
PREFIX = "io.modelcontextprotocol/"
NETWORK = (OSError, http.client.HTTPException)


class Refused(Exception):
    """Stop without forwarding untrusted errors, input or credentials."""


class Unsupported(Exception):
    """Use a transport supported by this daemon."""


def credential(path):
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise Refused
        data = stream.read(4097)
        if len(data) > 4096 or not re.fullmatch(rb"[!-~]+", data.rstrip(b"\r\n")):
            raise Refused
        return data.rstrip(b"\r\n").decode("ascii")


def validate_command(path):
    info = path.lstat()
    if (not path.is_absolute() or not stat.S_ISREG(info.st_mode)
            or info.st_uid not in (0, os.getuid()) or info.st_mode & 0o022
            or not os.access(path, os.X_OK)):
        raise Refused
    for parent in path.parents:
        info = parent.lstat()
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid not in (0, os.getuid())
                or (info.st_mode & 0o022 and not info.st_mode & stat.S_ISVTX)):
            raise Refused


def frames(response):
    """Read bounded SSE data, including multiline events. Ignore heartbeat comments."""
    data = []
    remaining = 65536
    while line := response.readline(remaining + 1):
        remaining -= len(line)
        if remaining < 0:
            raise Refused
        line = line.rstrip(b"\r\n")
        if not line:
            if data:
                yield json.loads(b"\n".join(data))
            data = []
            remaining = 65536
        elif line.startswith(b"data:"):
            data.append(line[5:])


class Worker:
    def __init__(self, server_url, credential_file, context_id, instance, command):
        url = urlsplit(server_url)
        if (url.scheme not in ("https", "http") or not url.hostname or url.port == 0
                or url.username is not None or url.path not in ("", "/") or url.query or url.fragment
                or (url.scheme == "http" and url.hostname not in ("127.0.0.1", "::1"))
                or not re.fullmatch(r"[a-f0-9]{32}", context_id)
                or not re.fullmatch(r"[a-zA-Z0-9_.-]{1,64}", instance)):
            raise Refused
        self.url = url
        self.token = credential(credential_file)
        self.command = command
        validate_command(command)
        self.identity = {"context_id": context_id, "agent_instance": instance}
        self.filters = {**self.identity, "for_instance": instance, "strict_recipients": True,
                        "exclude_self": True, "page": True, "max_bytes": 262144}
        self.uri = f"comitia://contexts/{context_id}/messages"
        self.seen = 0
        self.reconnecting = False
        self.next_launch = 0.0
        self.changes = False

    @contextmanager
    def request(self, path, body, **headers):
        # Direct connection. No proxy lookup, redirect or alternate token destination.
        cls = http.client.HTTPSConnection if self.url.scheme == "https" else http.client.HTTPConnection
        conn = cls(self.url.hostname, self.url.port, timeout=40)
        try:
            conn.request("POST", path, json.dumps(body), {
                "Content-Type": "application/json", "Authorization": "Bearer " + self.token, **headers})
            with conn.getresponse() as response:
                if response.status >= 500 or response.status == 429:
                    raise OSError
                if path == "/mcp" and response.status in (400, 404, 405, 406):
                    raise Unsupported
                if response.status != 200:
                    raise Refused
                yield response
        except ssl.SSLCertVerificationError:
            raise Refused from None
        finally:
            conn.close()

    def call(self, route, **body):
        with self.request("/v1/" + route, body, **{"X-Comitia-Wire": "canonical"}) as response:
            if response.getheader("X-Comitia-Wire") != "canonical":
                raise Refused
            data = response.read((8 << 20) + 1)
            if len(data) > 8 << 20:
                raise Refused
            return json.loads(data)

    def mode(self, preferred):
        features = set(self.call("server_info")["server_info"]["features"])
        if not {"agent_instances", "replay_filters", "strict_recipients"} <= features:
            raise Refused
        self.changes = "context_changes" in features
        if preferred == "auto" and self.changes:
            return "stream"
        if preferred != "replay" and "wait_messages" in features:
            return "wait"
        return "replay"

    def cursor(self):
        return self.call("messages/cursor", **self.identity)["cursor"]

    def check(self):
        # Coalesce bursts. Re-read permissions and the harness cursor after
        # any delay. This process never acknowledges work for the harness.
        if (delay := self.next_launch - time.monotonic()) > 0:
            time.sleep(delay)
        after = max(self.cursor(), self.seen)
        # Bound the scan even when a busy writer keeps filling the next page.
        through_at_start = None
        if self.changes:
            through_at_start = self.call("contexts/changes", context_id=self.identity["context_id"])["sequence"]
            if through_at_start < after:
                raise Refused
            if through_at_start == after:
                self.seen = after
                return
        latest = 0
        while True:
            page = self.call("messages/replay", **self.filters, after=after)["page"]
            through = page["scanned_through"]
            if through < after or (page["has_more"] and through == after):
                raise Refused
            if page["messages"]:
                latest = page["messages"][-1]["sequence"]
                if not after < latest <= through:
                    raise Refused
            after = through
            if not page["has_more"] or (through_at_start is not None and after >= through_at_start):
                break
        if latest and self.cursor() < latest:
            self.launch()
            self.next_launch = time.monotonic() + 1
        self.seen = after

    def launch(self):
        try:
            validate_command(self.command)
            subprocess.run([self.command], cwd=self.command.parent, env={"PATH": "/usr/bin:/bin"},
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           check=True, timeout=300)
        except (OSError, subprocess.SubprocessError):
            raise Refused from None

    @contextmanager
    def stream(self):
        ident = secrets.token_hex(16)
        method = "subscriptions/listen"
        meta = {PREFIX + "protocolVersion": VERSION, PREFIX + "clientCapabilities": {},
                PREFIX + "clientInfo": {"name": "comitia-wake", "version": "1"},
                "comitia.dev/reconnect": self.reconnecting}
        self.reconnecting = True
        request = {"jsonrpc": "2.0", "id": ident, "method": method,
                   "params": {"_meta": meta, "notifications": {"resourceSubscriptions": [self.uri]}}}
        headers = {"MCP-Protocol-Version": VERSION, "Mcp-Method": method,
                   "Accept": "application/json, text/event-stream"}
        with self.request("/mcp", request, **headers) as response:
            if response.headers.get_content_type() != "text/event-stream":
                raise Unsupported
            events = frames(response)
            ack = next(events, None)
            if (not ack or ack.get("jsonrpc") != "2.0"
                    or ack.get("method") != "notifications/subscriptions/acknowledged"
                    or ack["params"]["_meta"][PREFIX + "subscriptionId"] != ident
                    or ack["params"]["notifications"].get("resourceSubscriptions") != [self.uri]):
                raise Unsupported

            def updates():
                for msg in events:
                    if msg.get("id") == ident:
                        return
                    if (msg.get("jsonrpc") == "2.0" and msg.get("method") == "notifications/resources/updated"
                            and msg["params"]["_meta"][PREFIX + "subscriptionId"] == ident
                            and msg["params"]["uri"] == self.uri):
                        yield None
            yield updates()

    def wait(self):
        self.call("messages/wait", **self.filters, after=self.seen, timeout_seconds=25, limit=1)

    def run(self, preferred, once=False):
        delay = 1
        while True:
            try:
                mode = self.mode(preferred)
                self.check()  # startup and reconnect, including gaps during outages
                if once:
                    return
                if mode == "stream":
                    try:
                        with self.stream() as updates:
                            self.check()  # close the race between initial replay and subscription
                            for _ in updates:
                                self.check()
                                delay = 1
                        # The server rotates healthy streams. Avoid spinning on short streams.
                        time.sleep(1)
                        continue
                    except (Unsupported, *NETWORK):
                        # A proxy can refuse or buffer the stream while REST
                        # still works. Check once via REST before retrying SSE.
                        mode = self.mode("wait")
                if mode == "wait":
                    self.wait()
                else:
                    time.sleep(2)
                delay = 1
            except NETWORK:
                if once:
                    raise
                time.sleep(delay)
                delay = min(delay * 2, 60)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--server-url", required=True)
    parser.add_argument("--credential-file", type=Path, required=True)
    parser.add_argument("--context-id", required=True)
    parser.add_argument("--instance", required=True)
    parser.add_argument("--command", type=Path, required=True)
    parser.add_argument("--once", action="store_true", help="Check the inbox at startup and exit")
    parser.add_argument("--mode", choices=("auto", "wait", "replay"), default="auto")
    args = parser.parse_args()
    os.umask(0o077)
    try:
        worker = Worker(args.server_url, args.credential_file, args.context_id, args.instance, args.command)
        worker.run(args.mode, args.once)
    except (Refused, *NETWORK, ValueError, KeyError, TypeError, AttributeError, RecursionError):
        sys.exit("Wake stopped. Check server access, private credentials and launcher settings.")


if __name__ == "__main__":
    main()

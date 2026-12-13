"""Reconcile managed identities through a provider and a private credential sink."""
from dataclasses import dataclass
import fcntl
import http.client
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import time
from typing import Protocol


@dataclass(frozen=True)
class Agent:
    session_id: str
    client_id: str
    subject: str | None
    status: str
    action: str
    generation: int

    @classmethod
    def parse(cls, row, issuer):
        # Only the configured provider and server-generated IDs may select
        # records. Names, owners and message bodies never become file paths.
        item = cls(**{name: row[name] for name in cls.__annotations__})
        statuses = {"create": "active", "rotate": "active", "enable": "active",
                    "disable": "disabled", "retire": "retired"}
        if (row["issuer"] != issuer or not re.fullmatch("[0-9a-f]{32}", item.session_id)
                or item.client_id != "comitia-" + item.session_id
                or item.action not in statuses or item.status != statuses[item.action]
                or type(item.generation) is not int or item.generation < 1
                or (item.action == "create") != (item.generation == 1)
                or (item.action in {"rotate", "enable"} and not item.subject)
                or (item.subject is not None and
                    (not isinstance(item.subject, str) or not item.subject or item.action == "create"))):
            raise ValueError("invalid agent request")
        return item


class Provider(Protocol):
    issuer: str

    def reconcile(self, agent: Agent) -> tuple[str, dict | None]:
        """Return the verified provider subject and active client configuration."""


def exchange(port, method, path, headers, body=None, success=(200,)):
    """Local demo transport. No redirects, ambient proxies or request logging."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
    try:
        conn.request(method, path, body, headers)
        res = conn.getresponse()
        data = res.read(2**20 + 1)
        if res.status not in success or len(data) > 2**20:
            raise ValueError("unexpected response", res.status)
        return json.loads(data) if data else None
    finally:
        conn.close()


def publish(path, config):
    if config is None:
        path.unlink(missing_ok=True)
        return
    # Close and flush before publication. A worker that already has the old
    # file open may finish reading it but will never see partial JSON.
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as tmp:
        try:
            json.dump(config, tmp)
            tmp.flush()
            os.fsync(tmp.fileno())
            tmp.close()
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


class Worker:
    def __init__(self, provider: Provider, output: Path, token: str):
        self.provider = provider
        self.output = output
        self.headers = {"Content-Type": "application/json", "X-Comitia-Wire": "canonical",
                        "Authorization": "Bearer " + token}

    def call(self, operation, **data):
        return exchange(8390, "POST", "/v1/agents/" + operation, self.headers, json.dumps(data))

    def sync(self, row):
        agent = Agent.parse(row, self.provider.issuer)
        subject, config = self.provider.reconcile(agent)
        if (not isinstance(subject, str) or not subject or (agent.subject and agent.subject != subject)
                or (agent.status == "active") != (config is not None)
                or (config is not None and (config["issuer"] != self.provider.issuer
                                            or config["client_id"] != agent.client_id))):
            raise ValueError("provider identity mismatch")
        publish(self.output / (agent.client_id + ".json"), config)
        self.call("sync", session_id=agent.session_id, generation=agent.generation, subject=subject)

    def poll(self):
        failed = 0
        for row in self.call("pending")["agents"]:
            try:
                self.sync(row)
            except (ValueError, KeyError, TypeError, OSError, http.client.HTTPException):
                # Leave failed generations pending. One broken identity must
                # not block a disable request for a different client.
                failed += 1
        return failed


def run(provider):
    os.umask(0o077)
    output = Path("/agents")
    ready = Path("/tmp/healthy")
    with (output / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        token = Path("/private/provisioner.token").read_text().strip()
        worker = Worker(provider, output, token)
        failures = 0
        while True:
            try:
                failed = worker.poll()
            except (ValueError, KeyError, TypeError, OSError, http.client.HTTPException):
                failed = 1
            if failed:
                failures += 1
                if failures % 10 == 0:
                    print("Provisioning pending. Check provider access and agent bindings.", file=sys.stderr)
            else:
                failures = 0
                ready.touch()
            time.sleep(2)

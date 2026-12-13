"""Keycloak adapter for the isolated local trial."""
import hashlib
import hmac
import json
from pathlib import Path
import re
from urllib.parse import urlencode

from worker import Agent, exchange, run


class Keycloak:
    host = "127.0.0.1:8443"
    origin = "https://" + host
    issuer = origin + "/realms/comitia"
    audience = "urn:comitia:api"
    clients = "/admin/realms/comitia/clients"
    # Same network namespace as the gateway. The administrative endpoint
    # stays on loopback and is never published through the HTTPS proxy.
    headers = {"Host": host, "X-Forwarded-Proto": "https", "X-Forwarded-Port": "8443",
               "X-Forwarded-Host": host}

    def __init__(self):
        self.installation = Path("/private/installation").read_bytes().strip()
        self.secret = Path("/private/keycloak.secret").read_text().strip()

    def login(self):
        params = urlencode({"grant_type": "client_credentials", "client_id": "comitia-provisioner",
                            "client_secret": self.secret})
        response = exchange(8180, "POST", "/realms/comitia/protocol/openid-connect/token",
                            {**self.headers, "Content-Type": "application/x-www-form-urlencoded"}, params)
        self.auth = {**self.headers, "Authorization": "Bearer " + response["access_token"],
                     "Content-Type": "application/json"}

    def api(self, path, method="GET", data=None):
        return exchange(8180, method, self.clients + path, self.auth,
                        json.dumps(data) if data is not None else None, (200, 201, 204))

    def definition(self, agent, marker):
        return {
            "clientId": agent.client_id, "enabled": False, "protocol": "openid-connect",
            "clientAuthenticatorType": "client-secret", "publicClient": False,
            "serviceAccountsEnabled": True, "fullScopeAllowed": False,
            "standardFlowEnabled": False, "implicitFlowEnabled": False,
            "directAccessGrantsEnabled": False, "defaultClientScopes": ["basic", "comitia-agent"],
            "optionalClientScopes": [],
            "attributes": {"comitia.owner": marker, "comitia.generation": "0",
                           "access.token.header.type.rfc9068": "true",
                           "access.token.signed.response.alg": "RS256",
                           "access.token.lifespan": "120"},
        }

    def lookup(self, agent):
        return self.api("?" + urlencode({"clientId": agent.client_id, "exact": "true"}))

    def reconcile(self, agent: Agent):
        self.login()
        marker = hmac.new(self.installation, agent.session_id.encode(), hashlib.sha256).hexdigest()
        clients = self.lookup(agent)
        if not clients and not agent.subject:
            self.api("", "POST", self.definition(agent, marker))
            clients = self.lookup(agent)
        client, = clients
        if not re.fullmatch("[a-f0-9-]{36}", client["id"]):
            raise ValueError("unexpected client ID")
        path = "/" + client["id"]
        current = self.api(path)
        attributes = current["attributes"]
        if (current["clientId"] != agent.client_id or attributes.get("comitia.owner") != marker
                or current["publicClient"] or not current["serviceAccountsEnabled"]
                or current["protocol"] != "openid-connect" or current["fullScopeAllowed"]
                or current["clientAuthenticatorType"] != "client-secret"
                or current["standardFlowEnabled"] or current["implicitFlowEnabled"]
                or current["directAccessGrantsEnabled"]):
            raise ValueError("unmanaged client")
        subject = self.api(path + "/service-account-user")["id"]
        if not subject or (agent.subject and agent.subject != subject):
            raise ValueError("subject changed")
        generation = int(attributes["comitia.generation"])
        if generation > agent.generation:
            raise ValueError("stale generation")
        active = agent.status == "active"
        if generation < agent.generation:
            # Persist the generation before acknowledging Comitia. A lost
            # acknowledgement must never cause a second secret rotation.
            if agent.action != "create":
                self.api(path + "/client-secret", "POST")
            attributes["comitia.generation"] = str(agent.generation)
            self.api(path, "PUT", {"clientId": agent.client_id, "enabled": active,
                                   "attributes": attributes})
        elif current["enabled"] != active:
            raise ValueError("unexpected client state")
        config = None
        if active:
            secret = self.api(path + "/client-secret")["value"]
            if not secret or "*" in secret:
                raise ValueError("cannot read client credential")
            config = {"issuer": self.issuer, "audience": self.audience,
                      "client_id": agent.client_id, "client_secret": secret,
                      "server_url": self.origin, "ca_file": "/issuer/ca.crt"}
        return subject, config


if __name__ == "__main__":
    run(Keycloak())

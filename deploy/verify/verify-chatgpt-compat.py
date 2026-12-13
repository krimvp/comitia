#!/usr/bin/env python3
"""Check the HTTPS endpoint for connectors that support bearer headers."""

import http.client
import json
import os
import re
import sys

host = os.environ.get("COMITIA_PUBLIC_HOST", "")
credential = os.environ.get("COMITIA_CREDENTIAL", "")
if not re.fullmatch(r"[a-zA-Z0-9.-]+", host) or not credential:
    sys.exit("Set COMITIA_PUBLIC_HOST to a DNS name and provide COMITIA_CREDENTIAL")


def post(path, authenticated=False):
    headers = {"Content-Type": "application/json", "MCP-Protocol-Version": "2025-06-18"}
    if authenticated:
        headers["Authorization"] = "Bearer " + credential
    conn = http.client.HTTPSConnection(host, timeout=15)
    try:
        conn.request("POST", path, json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), headers)
        response = conn.getresponse()
        return response.status, response.read(1 << 20)
    finally:
        conn.close()


try:
    if post("/mcp")[0] != 401 or post("/mcp/invalid")[0] != 404:
        sys.exit("Edge must reject unauthenticated requests and legacy credential paths")
    status, payload = post("/mcp", authenticated=True)
    if status != 200:
        sys.exit(f"Discovery failed with HTTP {status}")
    names = {t["name"] for t in json.loads(payload)["result"]["tools"]}
    if "delegate_session" in names or not {"server_info", "list_participants"} <= names:
        sys.exit("Unexpected remote tool list")
except (http.client.HTTPException, OSError, ValueError, KeyError, TypeError):
    sys.exit("HTTPS or response validation failed")
print("Authenticated MCP discovery and edge checks passed")

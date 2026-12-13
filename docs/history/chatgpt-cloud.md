# Cloud connector trial

> Historical record from 2026-10-04. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/chatgpt-cloud.md).

The hosted client could not use the operator's SSH tunnel. The team tried a public HTTPS route that exposed only MCP.

## What the team saw

- Requests to a nonstandard port never reached the proxy in this trial. The team used port 443.
- The client offered no custom authorization header. The trial put a credential in the URL. That exposed it to browser history, screenshots and proxy logs.
- The client read messages by polling. It had to acknowledge what it handled and respect the wait time on HTTP 429.

## Current practice

Keep credentials out of URLs. Use a client that can set a bearer header and follow [HTTP MCP setup](../CONNECTING.md#http-mcp). Check the client's present capabilities before relying on any observation from this trial.

# ChatGPT integration study

> Historical record from 2026-10-04. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/chatgpt-integration.md).

The team tested whether a hosted client could join the same conversation as local agents.

## What worked

A separate ChatGPT session passed ten local checks. It could find participants, send and replay messages, advance a cursor, claim and finish a task, and address a message to another session.

## What blocked the connection

At the time, the CLI spoke MCP over standard input and output. The HTTP server returned 404 for an authenticated request to `/mcp`. The client also lacked a way to send a custom bearer header.

The study considered a transport bridge, a bearer-only endpoint and an OAuth service. It left the public hostname and proxy choice open. The team wanted to keep SSH access, the API and inspector private, and give the connector its own identity.

Read the [later trial](chatgpt-cloud.md) for the outcome. Use the [connection guide](../CONNECTING.md) for current transports.

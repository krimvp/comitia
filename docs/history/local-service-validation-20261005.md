# macOS service checks

> Historical record from 2026-10-05. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/local-service-validation-20261005.md).

The original notes gave no run date or source revision. The date above marks the archive.

## What passed

- Both services started. After each process stopped, launchd started a new process. The conversation survived.
- Authenticated reads worked through the API and viewer proxy. Credential files had private permissions.
- The browser reconnected without a login form. The configuration endpoint returned a flag and kept credentials on the server.
- The viewer refused cross-origin requests, unknown host names, writes and grants.

The team did not reboot the machine. See [current macOS setup](../local-service.md#macos).

# How holst-cli works

The binary parses clap arguments and sets up stderr tracing. The library separates offline request preparation from Desktop activation, MCP dispatch and rendering. Board commands use the [Holst facade](https://holst.so/mcp) and serialize user text as JSON literals. The generic call path accepts a JSON object and preserves the complete successful server result. Board shortcuts extract the structured envelope. PNG output uses exclusive creation.

`src/mcp.rs` uses blocking reqwest on IPv4 loopback with proxies, redirects and automatic retries disabled. It negotiates MCP, preserves the session ID, handles JSON and SSE, checks request IDs and caps a response at 32 MiB. On the standard port it verifies the server name and attempts to close its session. Tool discovery is paginated. Local test ports suppress auto-start. The readiness check cannot establish workspace authorization.

`src/desktop.rs` uses Windows process paths and creation times to distinguish the CLI, its own Desktop child and a pre-existing client. A local event coordinates launches. The helper uses a foreground hook, an activity event and periodic window checks to disarm cleanup when ownership is uncertain. Only a single matching hidden main window is eligible for WM_CLOSE after 15 idle minutes. The helper never terminates processes. Startup visibility depends on the client honoring SW_HIDE.

See [the transport decision](decisions/0001-desktop-mcp.md) and [protocol tests](../tests/protocol.rs).

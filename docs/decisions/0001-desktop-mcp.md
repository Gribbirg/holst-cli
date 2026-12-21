# 0001 · Use the official Desktop MCP server

2026-12-21 · Accepted for the local CLI

Holst documents [access tokens](https://help.holst.so/article/29396), but the public help center does not document equivalent board endpoints for every operation. The [Desktop integration](https://help.holst.so/article/30416) advertises tools and input schemas at runtime. Use that interface with the existing signed-in account. Keep a generic tool command for new capabilities and short commands for common operations.

This requires a local GUI session and initial login. Windows can launch Desktop on demand. Calls are single-shot because a timeout can follow a committed edit. Use an explicit board ID for scoped actions so changing the active window cannot retarget an edit.

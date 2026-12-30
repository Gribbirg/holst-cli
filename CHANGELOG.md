# Changelog

## Unreleased

### Fixed

- Decode JSON text returned by Holst Desktop for board inventories and searches. Use the top-level `total` and `objects` fields. The generic `call` command still preserves the raw MCP result.

### Added

- [MIT License](LICENSE) for the project.
- Windows background launch, status, visible sign-in and guarded idle cleanup.
- Holst MCP discovery, guides, workspace listing, board resolution, creation, search, scripts, screenshots and generic tool calls.
- Local installation and agent skill with board-specific workflows.

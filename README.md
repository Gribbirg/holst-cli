# holst-cli

[Русский](README.ru.md) · [Agent skill](skills/holst/SKILL.md) · [Architecture](docs/architecture.md)

Use Holst boards from a terminal or a script. The Rust executable talks to the [official MCP server](https://holst.so/mcp) on `127.0.0.1:47641`. No model, Codex MCP registration or API token is required.

## Set up Windows

1. Install [Holst Desktop](https://holst.so/download). Open the app, select your server and sign in once. Board operations require membership and edit permission.
2. Run `pwsh -File ./install.ps1` with the Windows bundle, or from the source tree with stable Rust, Cargo and the MSVC build tools. It puts the command in `%LOCALAPPDATA%\Programs\holst-cli`, adds it to user PATH and installs the skill under `~/.agents/skills/holst` and `~/.claude/skills/holst`. Start a fresh terminal. Use `-InstallHome DIR` for an isolated install without PATH changes.
3. Try `holst status --json`. A ready server does not prove sign-in. Check with `holst workspaces`. If setup is incomplete or a consent prompt is pending, use `holst show`.

`holst start` and data commands reuse a running server or ask Windows to launch Desktop hidden. An application update or a prompt can make it visible. The guard attempts a normal window close after 15 idle minutes only for its own hidden Desktop. Seeing the window, switching to it or uncertain ownership cancels cleanup. No forced termination. Use `--no-start` to disable launch. For a custom installation set `HOLST_DESKTOP_EXE` to the absolute Desktop path. On macOS/Linux use `sh ./install.sh` with Desktop running manually.

## Examples in PowerShell

```powershell
holst tools
holst describe resolve_board
holst instructions
holst guide
holst guide holst://guide/holst-use-workflow
$id = (holst board resolve --json | ConvertFrom-Json).data.boardId
if (!$id) { throw 'Open an editable board first' }
holst board get $id --limit 20
holst board search $id 'Release' --json
holst screenshot $id -o view.png
holst board create 'Planning' --dry-run
```

Pass a quoted URL to `holst board resolve` instead of using the active tab. Resolution identifies the board and does not check access. `get` and `search` use the Holst JavaScript facade to return up to 50 object summaries by default. Search matches plain text substrings, ignoring case. The screenshot covers the viewport or a subtree with `--root ID`. Choose a new PNG file.

For advanced work see [board commands](skills/holst/references/board.md). Run only trusted scripts with `holst board run ID --file script.js --description "Describe this change"`. Read the API and workflow first. `holst call NAME --file args.json --json` invokes one server tool directly and returns the raw MCP result. Use `--file -` for stdin. Keep temporary asset and backup URLs private.

`--dry-run` validates local input and previews routing without starting Desktop or contacting MCP. It does not evaluate scripts or check remote permissions. `--json` emits one object. Exit codes are 0 for success, 1 for runtime failures and 2 for invalid syntax. Diagnostics go to stderr. With uncertain write results inspect the target before retrying. `--timeout` defaults to 45 seconds per request. `--port` targets a local test endpoint and disables auto-start.

With `--json`, `board get` and `board search` expose `total` (all matches) and `objects` (limited results) directly. Each object contains `id`, `type` and nullable `text`.

## Development

Run `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets --all-features -- -D warnings`, `cargo test --locked` and `cargo build --locked --release`. Tests use loopback fixtures and temporary files. See [AGENTS.md](AGENTS.md) and [contributing](CONTRIBUTING.md).

## License

[MIT](LICENSE)

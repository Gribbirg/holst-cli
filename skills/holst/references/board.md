# Board commands

- `holst board resolve [URL] --json` resolves a Holst link or the currently focused board. Use `data.boardId` from the result. If no board is active and the task concerns an existing board, ask for a link. Resolving a link does not prove access.
- `holst board get BOARD_ID --limit 50 --json` reads an object summary. `holst board search BOARD_ID "Вход" --limit 20 --json` searches node text. Prefer a scoped search when the user gives a phrase.
- `holst board create "Sprint plan" --workspace WORKSPACE_ID --json` creates a new board only when requested. Omitting `--workspace` uses the current home workspace. Check `holst workspaces --json` when the destination is unclear.
- `holst board run BOARD_ID --file task.js --description "Read selected IDs" --json` submits a trusted UTF-8 JavaScript program to `use_holst`. Use `--file -` for stdin. Scripts may change the live board. Inspect the script, verify the target and match the requested edit scope.

Before the first custom script read `holst instructions`, then `holst guide holst://references/holst-use-api.d.ts` and `holst guide holst://guide/holst-use-workflow`. Follow the relevant topic guides from `holst guide` for design, connectors, tables, assets and formatting.

For `get` and `search`, use the top-level `total` and `objects` fields. The limit caps the returned array, while `total` counts all matches. Each summary has `id`, `type` and nullable `text`. An active-tab resolution with `ok: true` and `data.boardId: null` means no board was selected. Use an explicit link.

A read-only example for a script file is `return holst.getSelection().map(n => ({id:n.id,type:n.type}));`. Keep IDs between calls, reacquire handles, await asynchronous operations and return plain JSON. Read back edits and use a screenshot for visual work. Return the durable `resultLink` from the successful operation when available.

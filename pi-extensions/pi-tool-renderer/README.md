# @vanillagreen/pi-tool-renderer

Tool and message displays for Pi. It provides compact output, optional file diffs and a tool for grouped read operations.

![tool_batch composite result with Read/grep/Bash rows](https://raw.githubusercontent.com/vanillagreencom/kendex/main/pi-extensions/pi-tool-renderer/assets/tool-batch.png) ![Edit tool with side-by-side diff renderer](https://raw.githubusercontent.com/vanillagreencom/kendex/main/pi-extensions/pi-tool-renderer/assets/edit-diff.png)

## Features

- Show compact tool rows with expandable output.
- Display file changes with side-by-side and word-level diffs.
- Group independent read operations into one result.
- Configure message layout and terminal symbols.

## Install

Requires Pi 1.0.1 or later. Update older Pi installations before installing this package.

- npm: `pi install npm:@vanillagreen/pi-tool-renderer`.
- kendex:
  - Add the declaration below to the project's `kendex.toml`, or to `~/.config/kendex/kendex.toml` for user scope.
  - Run `kendex update-pi`.

```toml
[pi-extensions."@vanillagreen/pi-tool-renderer"]
source = "kendex"
```

- Restart Pi after installation.
- Use `kendex update-pi --check` to preview the installation.

## How it works

Pi runs a tool and gives its call and result to the display extension. The extension formats those values using your settings. It shows a compact preview that you can expand. Optional diff views show changed files, and grouped read calls share one result display.

## Memory use

- The display retains at most one layout per user message. The source text, rendered Markdown and framed card each have a 65,536-character cache limit. Larger messages still display. The display releases a layout when Pi releases its message or closes the session.
- Grouped tool calls are tracked only while `stackToolCalls` is on.
- At most 256 grouped calls are kept, in groups of at most 64; older groups are dropped. Each keeps at most 16,384 characters of its result for the preview: the start for read and search calls, the end for bash.
- A dropped call that Pi draws again (ctrl+o, a resize) is shown on its own and is not kept.
- Grouped calls and the list of tool displays to refresh are cleared when a session starts or ends. A tool display Pi no longer shows is not kept alive.
- With `pendingStatusAnimation` on, a running tool row blinks until its result arrives, the agent run ends or the session ends. A row the agent run ended without a result does not blink again when Pi draws it again. The ids of those rows are kept until the session ends.
- A write diff is skipped if either file exceeds 700 KB. Edit hunks come from Pi's result patch, also capped at 700 KB. The row reports a skipped diff.
- Up to 256 running writes and whole-file edits share a snapshot limit. Each holds up to 700 KB of old text until the call finishes, the agent run ends or the session resets. Sessions without a UI retain no snapshots.
- Whole-file results store a fingerprint. Writes use their payload. Edits use the saved old file and Pi's patch, so a later write cannot supply the unchanged lines. Whole-file mode needs an identifiable target, no other call that could change that target, and a batch containing only edit, write, read, grep, find or ls calls. A write's removed lines compare with the file as it was before the calls that ran beside it. The default `hunks` setting records no fingerprint and takes no edit snapshots.
- Only the newest 32 successful edit and write rows on the current branch can show whole files. Every expansion checks up to 700 KB against the result's fingerprint. When a file differs, is missing or cannot be verified, a row with a diff keeps its hunks and shows a note. Matching text stays in memory while the row is expanded and eligible, and is released when the session ends.

## Setup

The settings editor writes project values to `.pi/settings.json`. The default user file is `~/.pi/agent/settings.json`. `PI_CODING_AGENT_DIR` changes the user directory. Package values are stored under `kendex.extensionManager.config["@vanillagreen/pi-tool-renderer"]`.

Open `/extensions:settings`; settings appear under the **Tool Renderer** tab. Project settings in `.pi/settings.json` apply only after Pi marks the workspace trusted.

- `enabled`: package toggle.
- `glyphStyle`, `globalGlyphStyleOverride`, `treeStyle`: Unicode or ASCII symbols. The global override forces one style across every kendex Pi extension and leaves tool, model and user content alone.
- `registerBatchTool`, `batchMaxCalls`, `batchCallTimeoutMs`: the `tool_batch` tool and its limits.
- `readOutputMode`, `searchOutputMode`, `bashOutputMode`, `mcpOutputMode`, and the `*PreviewLines` and `bashLiveOutputDelayMs`, `bashLiveTailLines`, `bashCollapsedLines`, `commandPreviewChars` budgets: how much of each result shows collapsed and expanded.
- `showReadImages`: images in `read` results; needs Pi's own `terminal.showImages` off.
- `renderMutationTools`, `splitDiffs`, `diffPreviewLines`, `diffExpandedLines`, `mutationCallPreview`, `mutationCallPreviewLines`, `shikiDiffs`, `wordDiffHighlights`, `diffBackgrounds`, `showDiffHunkMeta`: the edit and write diff view. Expanded diffs wrap long lines. The line limits count source lines. `renderMutationTools` is off by default, which keeps Pi's own edit and write view. Tool execution, argument preparation and prompt guidance remain with Pi. Pi and your tool selection control activation; compact drawing does not enable `grep`, `find` or `ls`.
- With `renderMutationTools` enabled, `diffExpandedContext` controls what Ctrl+O shows. Choose `hunks` (the default) for changes with nearby context, or `file` for the whole new file with changes marked. Whole-file rows need a result recorded with `file` enabled. If the whole-file diff, including removed lines, exceeds `diffExpandedLines`, the row keeps its hunks and reports the limit. Set `diffExpandedLines` to `0` to remove the line limit.
- `renderBashDiffs`, `renderGitDiffCommandDiffs`, `applyPatchRenderer`, `applyPatchPreview`, `applyPatchPreviewLines`, `genericToolRenderers`: diffs and views for tools other than edit and write.
- `compactUserMessages`, `userMessageTrailingBlankLine`, `compactCompactionMessages`, `compactSkillMessages`, `alignAssistantMessages`, `styledCodeBlocks`: message rendering.
- `toolChrome`, `rightMarginGuard`, `pendingStatusAnimation`, `workingIndicator`, `maxLineWidth`: borders and the hard cap on one rendered line.
- `stackToolCalls`, `stackChildDisplay`, `hideStackChildRows`: the stacking of consecutive native tool calls. `stackChildDisplay` stays `rows` because it has no effect while `stackToolCalls` is off, which is its default.

Maintainer notes are in [DEVELOPMENT.md](DEVELOPMENT.md).

## Licence

[MIT](https://github.com/vanillagreencom/kendex/blob/main/LICENSE)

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
- A write diff is skipped if the old file or new content exceeds 700 KB. The row reports the skip. At most 256 writes retain old content for display until they finish, the agent run ends or the session resets. Sessions without a UI retain none.
- An edit's hunks come from Pi's result patch, without reading the file. A patch over 700 KB is not shown, and the row says the diff was skipped.
- With `diffExpandedContext` set to `file`, the renderer stores a 64-character SHA-256 in the result details, not the file text. For an edit it hashes the bytes observed on disk when its result handler runs, after Pi finishes the edit. That read is not atomic with Pi's write. For a write it hashes the bytes of the write's payload. An edit gets no hash if another edit or write to the same path runs at the same time. Two spellings of one file, such as a link and its target, count as different paths. Paths that Pi versions read differently get no hash either, for edits and writes. Tracking holds at most 256 running edit and write calls. Headless sessions and the default `hunks` mode do not capture hashes.
- Only the newest 32 successful edit and write rows on the current branch can show whole files. Each expansion checks up to 700 KB of disk bytes against the stored hash. If they differ or the file is missing, the row keeps its hunks and says the file changed. If they match but the edit's diff does not fit the file, because something else changed the file before it was hashed, the row keeps its hunks and says so. It also keeps them if the whole file has more diff lines than `diffExpandedLines`. The row keeps matching text only while expanded and inside that window. A row without a hash also keeps its hunks.

## Setup

The settings editor writes project values to `.pi/settings.json`. The default user file is `~/.pi/agent/settings.json`. `PI_CODING_AGENT_DIR` changes the user directory. Package values are stored under `kendex.extensionManager.config["@vanillagreen/pi-tool-renderer"]`.

Open `/extensions:settings`; settings appear under the **Tool Renderer** tab. Project settings in `.pi/settings.json` apply only after Pi marks the workspace trusted.

- `enabled`: package toggle.
- `glyphStyle`, `globalGlyphStyleOverride`, `treeStyle`: Unicode or ASCII symbols. The global override forces one style across every kendex Pi extension and leaves tool, model and user content alone.
- `registerBatchTool`, `batchMaxCalls`, `batchCallTimeoutMs`: the `tool_batch` tool and its limits.
- `readOutputMode`, `searchOutputMode`, `bashOutputMode`, `mcpOutputMode`, and the `*PreviewLines` and `bashLiveOutputDelayMs`, `bashLiveTailLines`, `bashCollapsedLines`, `commandPreviewChars` budgets: how much of each result shows collapsed and expanded.
- `showReadImages`: images in `read` results; needs Pi's own `terminal.showImages` off.
- `renderMutationTools`, `splitDiffs`, `diffPreviewLines`, `diffExpandedLines`, `diffExpandedContext`, `mutationCallPreview`, `mutationCallPreviewLines`, `shikiDiffs`, `wordDiffHighlights`, `diffBackgrounds`, `showDiffHunkMeta`: the edit and write diff view. Expanded diffs wrap long lines. The line limits count source lines. `renderMutationTools` is off by default, which keeps Pi's own edit and write view. Tool execution, argument preparation and prompt guidance remain with Pi. Pi and your tool selection control activation; compact drawing does not enable `grep`, `find` or `ls`.
- `renderBashDiffs`, `renderGitDiffCommandDiffs`, `applyPatchRenderer`, `applyPatchPreview`, `applyPatchPreviewLines`, `genericToolRenderers`: diffs and views for tools other than edit and write.
- `compactUserMessages`, `userMessageTrailingBlankLine`, `compactCompactionMessages`, `compactSkillMessages`, `alignAssistantMessages`, `styledCodeBlocks`: message rendering.
- `toolChrome`, `rightMarginGuard`, `pendingStatusAnimation`, `workingIndicator`, `maxLineWidth`: borders and the hard cap on one rendered line.
- `stackToolCalls`, `stackChildDisplay`, `hideStackChildRows`: the stacking of consecutive native tool calls. `stackChildDisplay` stays `rows` because it has no effect while `stackToolCalls` is off, which is its default.

Maintainer notes are in [DEVELOPMENT.md](DEVELOPMENT.md).

## Licence

[MIT](https://github.com/vanillagreencom/kendex/blob/main/LICENSE)

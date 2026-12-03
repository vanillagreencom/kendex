---
name: slack
description: "Load to bind an overseer's mailbox to a private Slack channel, run or check the relay, or post an alert or a file to Slack."
summary: "Relays one checkout's overseer mailbox to one private Slack channel and back, over Socket Mode or a hosted receiver's queue; reads through the mailbox store and writes through lane-mail."
license: MIT
user-invocable: true
dependencies:
  required: [communication, mailbox, orch]
  optional: [linear]
metadata:
  author: vanillagreen
  source: kendex
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
tags: [orchestration]
---

# Slack

The relay between one checkout's overseer mailbox and one private Slack channel. Mailbox reads use the mailbox package installed beside Slack inside the relay process. Writes use the bound checkout's `lane-mail`. The relay keeps its own record under `tmp/slack/`.

```bash
.agents/skills/slack/scripts/slack setup [--root ROOT] [--name NAME | --take CHANNEL_ID]
.agents/skills/slack/scripts/slack listen --root ROOT [--root ROOT]... [--once]
.agents/skills/slack/scripts/slack listen --status --root ROOT [--root ROOT]...
.agents/skills/slack/scripts/slack deliver --root ROOT < event.json
.agents/skills/slack/scripts/slack post [--root ROOT] [--channel ID] --text TEXT [--mention] [--file PATH]... [--thread TS] [--update TS]
.agents/skills/slack/scripts/slack read --channel ID (--ts TS | --latest N)
.agents/skills/slack/scripts/slack compact [--root ROOT]...
.agents/skills/slack/scripts/slack install --root ROOT [--root ROOT]... [--print]
```

What each verb does, every setting, and every keyed line: `slack --help`.

## Rules

- Socket Mode is the standard mode without a hosted receiver: one app per machine and one relay per app over that machine's roots. Slack sends each message to one of an app's open connections.
- A hosted receiver uses one app per workspace.
  - Set `SLACK_INBOUND=queue` before setup and listen.
  - Its worker calls `slack deliver --root ROOT`.
  - Switching keeps the binding and journal.
- Webhooks cannot work through a proxy that swaps headers only. Every message post uses `chat.postMessage`.
- A relay reads its settings at start.
  - After changing `SLACK_OWNERS`, run `slack setup` for each bound root: it invites an added owner to the channel and restarts the unit `install` wrote.
  - A plain restart drops a removed owner but never invites an added one.
  - After changing either token, restart the relay.
- The channel binding is installation state written by `setup`, never a setting.
- The alert channel is the caller's `--channel` argument.
- Settings live in the project's `kendex.settings.toml` and the two tokens, `SLACK_BOT_TOKEN` and `SLACK_APP_TOKEN`, in its private env file: [kendex.settings.toml.example](kendex.settings.toml.example).

## Message standard

- `markup.py` owns outbound tracker links and their representation.
- Pull requests use `OWNER/REPO#N`, or `REPO#N` and `#N` in the sending repository.
- Commit hashes link only when Git finds one commit in that repository.
- The relay and `slack post` keep secret-pattern matches unexpanded for refusal. Other bare tracker ids link before the final secret check and Markdown cap.
- Existing links, Slack angle tokens, bare URLs, inline code and fenced code stay literal. Never put a tracker id in a code span.
- `slack post` text without `--file`, and the relay's ask, notice and answer posts, go out as standard Markdown, which Slack renders: `**bold**`, lists, headings, links and code blocks.
- Slack takes at most 12,000 characters of standard Markdown.
  - `slack post` refuses a final linked body past that cap as `text-too-long`. Send the long part as a file.
  - The relay checks the full question, options or required evidence, draft and deadline before it sends. If the text exceeds the cap, it can post a short question and the confirmed ask issue link. Otherwise, shorten the question or link the detail in a file, issue or report.
- A file's comment, the text beside `--file` or a notice's `--attach`, is written in standard Markdown like any post. It is outside the 12,000-character cap, and Slack's own message limits still bound it.
- Repeat `post --file` for related files in one share with one comment. An input or upload failure shares no partial group.

## Owner asks

The relay presents each admitted ask in a Slack thread. The owner can answer there. A notice that references the bound ask follows it there, including a request to explain a bare close in Linear. A mailbox resolution closes the question. A delegated replacement can continue in the same thread, and the relay routes a reply to the latest question posted before it. [Journal parent pointers](schemas/journal.md#parent-pointers)

The native `/asks` and App Home commands can both use Jarvis's `owner-asks render`. The renderer reads active and set-aside questions at one revision. App Home reads again on open. A reply to `/asks` is a snapshot.

## Doctor row

`slack listen --status` prints one `slack: slack-relay=ROOT state=ok|failing|stale|never` line per root. The fields of the row: [schemas/journal.md § The status record](schemas/journal.md#the-status-record).

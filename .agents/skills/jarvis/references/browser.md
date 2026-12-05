# Browser

## Browser guide

Follow these routes in order. For a human check on any route, follow [Bot checks](#bot-checks). Decline any CAPTCHA action offered by the harness.

### 1. Assistant automation profile

Start in the assistant's separate automation profile. The user keeps control of their mouse and keyboard and can see the automation window when their home is configured to show it. Move to route 2 if automation is unavailable, the site refuses automation, or the task needs the user's signed-in browser.

- Before using automation, run `agent-browser skills get core`.
- Read the guide that the installed CLI returns.

#### Profile and tabs

- Use the packaged [jarvis-browser](../scripts/jarvis-browser) to open the task's URL. Platform: Linux and macOS.
- Read its `--help` for configuration and command syntax.
- Configure the driver:
  - Set `JARVIS_BROWSER_PROFILE` to the absolute path of the assistant's profile.
  - Set `JARVIS_BROWSER_COMMAND` when the browser needs an explicit executable.
  - Set `JARVIS_BROWSER_DOWNLOADS` to an absolute downloads directory when the home needs it. The downloads directory applies when the driver opens a closed profile.
  - Set `JARVIS_BROWSER_CLASS` to the window's app id when the home needs it.
  - Keep profile paths and machine-specific settings in the consumer's local configuration.
- For concurrent profiles, set `JARVIS_BROWSER_PORT=0` so `jarvis-browser` allocates a free loopback debugging port before starting Chromium for each profile.
  - `task launch --browser` supplies this setting and the task's profile together.
- With no configured executable, the driver detects Chromium, Chrome, Brave or Edge.
  - Use the plain invocation as the service form: the browser replaces the driver as the unit's main process.
  - Pass `--detach` from a terminal when the task must continue there: the driver checks the request, starts the browser in its own session and returns.
- Connect to the browser:
  1. Launch the browser.
  2. Follow the installed browser guide for the connection command.
  3. Connect `agent-browser` only to the assistant's profile, using the port `jarvis-browser --port` prints. With port `0`, readback waits for the requested profile's live browser endpoint and refuses if it is unavailable.
  4. Check the site and account after connection.
- Keep the same profile and port setting for launch and readback.
- For a vendor CLI's browser sign-in, put the directory `jarvis-browser --shim` prints first on that CLI's `PATH`. Platform: Linux.
  - Its `xdg-open`, `x-www-browser` and `www-browser` open the sign-in page in the assistant profile and return at once.
- Open only the tabs needed for the delegated task.
- Close them when the work ends.
- After a vendor CLI's browser sign-in, remove query strings from every URL in a tab list, including URLs used as titles, before logging or reporting it.
  - Sanitize the list before any raw tool output reaches a log.

### 2. Harness browser extension

Use the harness's extension in the user's regular browser after they agree to use of their profile. Open tabs for the task and limit site permissions to its domains. Run one extension session per account with one connected browser. The user can see the tabs and keeps control of their mouse and keyboard.

Move to route 3 if the user declines profile use, the harness has no extension route, the extension is unavailable, the same error repeats three times after a reconnect, or the site refuses extension access.

### 3. Desktop input in a regular browser

Use a regular browser window with the user's mouse and keyboard under [Desktop and terminal](computer-use.md#desktop-and-terminal). The user sees the window and the input as it happens. Move to route 4 if desktop input is unavailable, the user declines it, or this route cannot finish the task.

#### Desktop input

- For an approved mouse, keyboard or capture action, use the packaged [human-input](../scripts/human-input). Platform: Linux Wayland.
- Read its `--help` for command syntax and the tools each action requires.
- Supply text through standard input to the `type` action, which prints nothing.
  - To type a secret, run `human-input type < FILE` on a mode-600 file from [accounts-and-secrets.md:Secret transfer](accounts-and-secrets.md#secret-transfer).
- Give `shot` an absolute path under the home's scratch folder. It creates a protected capture file and refuses to overwrite an existing file.
- Apply [Forms and captures](#forms-and-captures) to input and screenshots. The input driver does not change the [bot-check handoff](#bot-checks).

### 4. User handoff

When the assistant cannot finish, put the page in front of the user or send a link they can open. Give them any text they need and identify the step to take. The user sees the page and controls the browser and input. For a human check, follow [Bot checks](#bot-checks), including its condition for resuming.

### Harness extension support

| Harness | Regular browser extension route | Vendor sources checked 2026-11-29 |
| --- | --- | --- |
| Claude Code | Claude in Chrome connects the CLI to Chrome, Edge or another supported Chromium browser. | [Anthropic](https://code.claude.com/docs/en/chrome) |
| Codex (ChatGPT) | The ChatGPT browser extension is documented for Codex chats in the ChatGPT desktop app. Codex CLI support is unverified. | [Browser extension](https://learn.chatgpt.com/docs/chrome-extension.md), [Codex CLI](https://learn.chatgpt.com/docs/codex/cli.md) |
| Copilot CLI | Browser use is in public preview in Chrome and Edge. Edge also requires Chrome to be installed. | [GitHub](https://docs.github.com/en/copilot/concepts/agent-capabilities/agent-powered-workflows-and-operations/browser-use) |
| Pi | Pi ships without a built-in browser extension. | [Pi built-in tools](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/settings.md#tools), [Pi 0.83.0 README](https://unpkg.com/@earendil-works/pi-coding-agent@0.83.0/README.md) |

## Forms and captures

- Capture only the element or rectangle under judgement.
- Open a saved picture only when a model must judge it.
- Use an absolute capture path under the home's scratch folder in [computer-use.md:Scratch files](computer-use.md#scratch-files).
- Check the site, signed-in account and destination before filling a form.
  - Fill from the approved source values.
  - Leave an unknown value unresolved rather than guessing it.
- For a finance or tax form, also apply [finance.md:Forms](finance.md#forms).
- Read back entered values before submission without revealing protected fields.
- Apply [decisions.md:Authority](decisions.md#authority) to submission and any external commitment.
- Keep secrets out of snapshots and screenshots.
  - Disable capture while a protected field, recovery code or credential is visible.
  - Move the value through [accounts-and-secrets.md:Secret transfer](accounts-and-secrets.md#secret-transfer).
- On a financial, medical, insurance or identity page, mask each identifier-like number in copied page text, reports and captures to its last four digits, unless the brief names that exact value as wanted.
  - An identifier is a run of five or more digits that identifies an account, card, routing destination, policy, member or government id, including digits separated by spaces or punctuation.
  - A vendor's free-text description is page text, not a field to copy whole.
  - Take no screenshot of such text unmasked: crop or skip it.
  - Amounts, dates, quantities and postal codes are not identifiers; provide them when the brief asks for them.
- Check the form's result at the service. An entered field alone does not prove that submission succeeded.

## Bot checks

1. On a bot check, slow down first.
   - Reduce request frequency.
   - Use the site's supported access route.
2. If the check remains, hand that step to the user.
   - Explain which site and action need their input through [communication.md:Message types](communication.md#message-types).
3. Resume only after the user completes the check and the service shows access. Do not bypass the check.

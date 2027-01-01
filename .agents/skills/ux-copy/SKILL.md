---
name: ux-copy
description: "Load when writing or reviewing any text a person sees in a product, including screens, command output, notifications, emails, and store pages."
license: MIT
user-invocable: true
metadata:
  author: "vanillagreen"
  source: "kendex"
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
---

<!-- kendex:project-instructions:start -->
## Project Instructions

<!-- kendex:shared-instructions:start -->
Problems with a kendex-owned skill go through `kendex report`; check ownership in the file first.
<!-- kendex:shared-instructions:end -->
<!-- kendex:project-instructions:end -->

# UX copy

Apply these rules to all new and changed text a person sees in a product: screens, error and refusal messages, notices, first-run text, command output, terminal prompts, emails and store pages. Include text stored outside view files. Use `docs-writing` for documentation and `communication` for messages to the owner.

## Required rules

- **Keep wording consistent across the product.** Read the project’s design system first for names and tone. It decides them within the rules below. Then read the text users already see and search for it in the source. Use the same name for the same thing. Explain the same action or problem the same way, with a consistent tone and sentence style. When existing wording conflicts, follow the design system. Where it gives no answer, choose the clearest wording already in use and apply it throughout the text you change and name the places that still differ in the pull request. If the product says “folder” and starts instructions with an action, “A directory can be selected here” → “Choose a folder.”
- **Write for someone who does not know the product.** Use plain, concrete words. Avoid vague or figurative language. On first run, “Start with a solid ground” → “Choose which apps to open at sign-in.” Use internal or technical terms only when the user acts on them. An ordinary word can be an internal term too. “Its glass is on the glass page” → “Change the panel’s transparency in Appearance.”
- **Name the exact thing the user needs.** Give the name they need to find or use it. When UxPlay is required, “AirPlay needs another program” → “Install UxPlay to receive AirPlay streams.”
- **Make each choice and control label clear on its own.** In a setting for when a panel stays visible, “Until a window opens” → “Stay visible until an app window opens.”
- **Show text only when it helps the user.** Keep what users need to know or act on. Omit what they already know or what the title or control already says. “Dropdown menus: dropdown menus are menus that expand a list when clicked.” → Omit the line.
- **Use everyday phrasing people expect.** For relative times, “this minute” → “just now”.
- **Use one short sentence when it is clear.** Add words when they make the meaning clear. In a notice, “Try again later” → “Wait until the upload finishes, then try again.”
- **Give higher-stakes choices more care.** For choices that are critical, risky, irreversible, destructive or affect security, state the exact effect and check the wording closely. In a terminal prompt, “Delete this backup? [y/N]” → “Permanently delete the June 12 backup from this drive? You won’t be able to restore files from it. [y/N]”

## Confirmation and empty states

- Use the confirmation message to give details the user needs to check that the title and buttons leave out. Name the items or values that will change and explain what will happen. If replacing a transcript deletes the old one, “Click Replace to replace this transcript.” → “Your current transcript will be deleted.”
- Explain an empty area when its meaning is unclear. Give an action when it helps. “Nothing here” → “No transcripts yet. Record a meeting to create one.”

## Existing text

Installing this guide starts no review of older text. A project can choose one as a separate task.

## Pull requests

For each visible string the change adds or changes, list its exact before and after text in the pull request body. Identify where it appears and mark the before value as absent for a new string. Apply the rules to each after value before submitting.

# A person is asked only for what kendex cannot finish alone

Read before adding an event, a notice, a badge, a toast or a dialog to the desktop app.

## The approach

Classify each event once. The class determines where the event appears, its tone, dismissal and read state. Keep Problems and Decisions visible when a person must act before kendex can finish. Use a Notice, Update or Result for events that inform. Healthy means there is no Problem or Decision.

## Why

When informative events raise the same alarm as blockers, the person can miss a Problem that requires action. Shared classification also keeps Home, the footer and the Problems page in agreement.

## Rules

- Do derive every row in [`attentionRows`](../../ui/src/components/home/attention-rows.ts) and gather its inputs in `useAttentionRows`. Home, the status footer and the Problems page share that result.
- Do take every tone from `CLASS_TONES` there, never a tone literal; the token values live in `ui/src/index.css`.
- Do give a Problem and a Decision no dismiss control and no read state; they stand until the next read no longer finds them or the person decides.
- Do give a Notice and an Update a dismiss control, with read state keyed by slot and identity in `ui/src/stores/read-notices.ts`, so a changed set is unread again.
- Do draw Home's rows in class order: Problems, Decisions, Updates, Notices.
- Never make a Result a row: a toast or the error dialog carries it and nothing keeps it.
- Never count a blocked place more than once in the footer, however many declarations it holds.

Review checks shared classification, dismissal and counts against these rules.

## The canonical example

`ui/src/components/home/attention-rows.ts::attentionRows` derives the shared rows, with `CLASS_TONES` as their tone source. Add a new event producer there so every surface reads the same classification.

## Revisit when

An event appears that blocks kendex and that the person can still reasonably dismiss, so the two persistent classes no longer cover it, or a surface outside Home needs its own count of one class.

## Not governed

The producer owns the wording and the action that clears its item. [UI guidance](../../ui/AGENTS.md) owns the tone tokens.

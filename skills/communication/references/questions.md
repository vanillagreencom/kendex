# Questions

Read when requesting a decision or action. The caller decides whether to ask and which options it can offer.

- Call each decision or action the owner owes an Owner Task. Use Owner Tasks for a list.
- Open each Owner Task with that name and the first sentence stating what the owner must decide or do and on which item. For other readers, use the same request formats without the Owner Task label.

## Decision requests

- Ask one question per message.
- When a chat or relay may show only the ask's first sentence, name the person's decision and its subject in that sentence, for example 'Owner Task on ITEM: decide whether to ...'.
- Give the options and a recommendation.
- Use the [visible comparison](#today-and-after).
- Each option states its gain, its cost and the likelihood of that cost.

## Today and After

- Show Today and After side by side in the words of the screen or app the person uses.
- For a fault or behaviour with no screen to show, tell the events in order. Say what the person does, what the program does next, and what goes wrong for the person. Say when the case is made up.
- A comment or completion summary states only the changed result, with its comparison where a decision needs it.
- A goal statement alone never replaces the Today and After picture.
- For a folder change, show the folders today and where each moves.

## CEO questions

```text
Owner Task on [ITEM], [SUBJECT]: [DECISION NEEDED AND WHAT IT CHANGES FOR THE USER, ONE SENTENCE]

**A. [OUTCOME OF THE FIRST PATH]**

[ONE OR TWO PLAIN SENTENCES SAYING WHAT THE USER GETS, WHAT IT COSTS THEM AND HOW LIKELY THAT COST IS]

**B. [OUTCOME OF THE SECOND PATH]**

[ONE OR TWO PLAIN SENTENCES SAYING WHAT THE USER GETS, WHAT IT COSTS THEM AND HOW LIKELY THAT COST IS]

**Recommended:** [A OR B], because [ONE SENTENCE IN OUTCOME TERMS].
```

- Use outcomes only.
- Name no mechanism the person does not act on and no option by its internal name.

## Engineer questions

```text
Owner Task on [ITEM], [SUBJECT]: [QUESTION] [OPTION_A] | [OPTION_B], with [RECOMMENDED_OPTION] recommended.
```

## Action requests

- Open the request with 'Owner Task on [ITEM], [SUBJECT]: [ACTION THE OWNER MUST TAKE, ONE SENTENCE]'. Use that same sentence for the mailbox's `--do` value, which becomes the title of the Linear issue.
- Give numbered steps in plain words, with one action per step.
- Say what evidence closes the request.
- State what the deadline does.
- Omit the recommendation when the caller's ask form records none.

## Opening question

When the caller offers `idle` and `tracker` for an empty work queue, use:

```text
Owner Task: choose what to work on next. Reply with issue ids or describe it, or answer tracker to take work from the tracker. With no answer by the deadline I wait for your reply.
```

# Reports and briefings

Read when writing a report, briefing, work-item description, comment or completion summary. Use the wording and markup in [messages](messages.md).

## Work story

- Write a plain briefing as a chain of events.
- Open each area with good or bad, done or incomplete, and why.
- Then connect its goal, progress, completed work, remaining work, failures and the action taken.
- Use the person's words for the problem, its state and the outcome they experience.
- State the goal as the outcome the person needs.
- Put the observed reading beside the goal.
- A measure alone is not the goal.
- Apply the [visible comparison](questions.md#today-and-after).
- Keep technical detail on the tracker item.
- A report names the author's own misses since the previous report.
- Give each miss its cause and the fix, or the reason no fix is needed.

## Work-item descriptions and comments

Descriptions explain the person's problem and why the work matters. Follow the owning package's description template for its quoted Story and Why this matters opening and body sections.

Comments:

- A comment records one change, reading or decision.
- Start with its result for the person, with the earlier and current behavior in plain words where that comparison applies.
- Do not repeat the issue's Story or Why this matters.
- A question starts with the decision needed.
- A machine-read marker that must be first, such as `Proposal:`, stays first. The plain explanation follows it.
- The tracker's author and date are sufficient unless a reading needs its own observation date or delegated authority.

Markup:

- Use `##` for body sections and `###` for subsections in descriptions and ordinary comments.
- Use `**Label**: value` for record fields at line start.
- Put blank lines between paragraphs, between every filing-record field, before and after every section heading, and around lists.
- Quote source words under Evidence.
- Reserve other blockquotes for the description's opening blocks and the report's overview paragraphs.
- Omit empty sections and optional fields.
- Keep every required value and the owning writer's markers, evidence bindings and authority records.

## Reports

- Say the outcome for the person or fleet. A project name or item title does not replace its effect.
- A report does not retell each item's Story.
- Link each work item to its owning tracker issue: the Linear issue for a Linear item or the GitHub issue for an `issue-N` item. Do not use its pull request or commit as the work-item link.
- Put detail in the report file.
- Send one post per report, not a thread of fragments.
- Give each blocked item its cause and next action.
- Read each Numbers cell from its source before delivery. If the read cannot fill the cell, give its cause in a few plain words.
- Use the issue ID alone as the link label in a plain item line.
- Read the issue's Story and Why this matters to find a plain outcome when the title or the first Story sentence is technical.
- Under each issue listed in Issues created, put one indented `Why:` bullet with the reason in one line. Say when the item gives no plain reason.

## Report opening

- Open with Overall in the [summary template](#summary-template).
- Put the repository's outcome readings in Readings, each with its date, scope and source.
- Name the decision taken when the reading moved.
- Omit a reading when it has no change and no decision.
- Reuse existing evidence comments and rulings.

## Evidence

- List completed work only after its acceptance check passes.
- Put a merge under Completed only after reading it from the source service in this session. An agent's notice that it is merging, or an approval, is not a landing.

## Waiting on you

- Write `Nothing` under **Waiting on you** when it is empty.
- Read current open requests and the person's replies since the last report when writing it.
- Do not copy this section from a handoff.
- Keep a step here only when no available tool can do it.
- Name each open ask by its question, so the person can find its thread.
- Link each unanswered decision.
- State what its deadline does and when, using the [person's time zone](messages.md#times).
- This section is never empty while an ask is open.

## Account headroom

- Report headroom for every harness the consumer runs.
- Put one line per provider under Headroom remaining, with its remaining percent and account count.

## Summary shape

A consumer's user instruction that sets a report format for its reader overrides the shared format for that reader.

Jarvis and overseer reports follow the [summary template](#summary-template). Keep its quote opening, full code-block headers, opening bold bracketed linked item ids, bold bullet labels, plain italic section notes and inline Next report line.

- Use no emoji, dividers or spacer lines.
- Ordinary Slack messages follow [Slack messages](messages.md#slack-messages).
- The first three sections use plain sentences with no engineering language.
- Overall uses one or two sentences.
- The prose lines of the first three sections have no 20-word limit.
- Put one item and one sentence per bullet line, at most 20 words.
- In plain reports, say what the item does for a user or for the work, and where it stands. Give the cause of a delay in one plain clause.
- Leave out engineering titles used as the outcome, file names, line counts, review details and an item ID used as the sole reason for a delay.
- Use indented sub-bullets and third-tier bullets for detail, with each figure on its own sub-bullet.
- Italicize parenthetical text, including its parentheses.
- Keep top-level bullet lines within the caller's line cap. Prose, headers, blank lines, sub-bullets, third-tier bullets and the Next report line do not count.
- Leave excess items in the report file.
- Never pack a line to fit the cap.

## Summary template

Use this mrkdwn template for the report file's comment. For a post without a file, use standard Markdown under [References and markup](messages.md#references-and-markup).

- Use each section where it applies.
- Keep the general format and the section order.
- Give Overall, What's going well and What's not going well separate quote blocks, with an unquoted blank line between them in both forms.
- Apply the [work story](#work-story) to each What's not going well problem: state the action taken, or that nothing is being done and why.
- Apply [Evidence and costs](messages.md#evidence-and-costs) to each Readings line: state its meaning and the action taken.
- Use the plain item-line rule in [Summary shape](#summary-shape) for the report body as well. For example, change “Every icon draws on whole device pixels: built except for three app files that HT-2607 still holds” to “Icons look sharp at every screen scale: finished, and it merges after the Settings change it shares files with.”

For standard Markdown, use this opening and convert the remaining mrkdwn example under [References and markup](messages.md#references-and-markup):

```markdown
> **Overall:** [Overall outcome.]

> **What's going well:** [Progress and its effect.]

> **What's not going well:** [Each problem and action taken, or no action and why.]
```

The figures and items below are fictitious examples, not readings. Replace Jarvis with the reporting session's name.

````text
> *Overall:* CI work is ahead of plan this week, and lanes now finish within the day. Account room is the one risk until Saturday's resets.

> *What's going well:* Merges reach main within an hour of review. The new lane order spends prepaid credit before it expires.

> *What's not going well:* Two kendex lanes ran past 16 hours on repeated test failures; I narrowed their failing checks. Finished work still waits a day for its post-merge check; I started checking the oldest today.

```
Readings
```

- Post-merge checks waiting delay acceptance; I started with the oldest:
    - 90 kendex _(median 35 h)_: Acceptance is late; I started checking the oldest today.
    - 10 fleet: Acceptance is late; I started checking these after kendex.
- 3 lanes past 3.5 hours at 9:30 am need help; I inspected their failures:
    - *<https://linear.app/your-workspace/issue/KEN-0002|[KEN-0002]>* _(17 h)_: Review blocks progress; I sent the setup decision.
        - _Paused for a design review of its test setup; I sent the decision._
    - *<https://linear.app/your-workspace/issue/HT-0003|[HT-0003]>* _(8 h)_: Repeated failures delay delivery; I narrowed its failing checks.

_*<https://linear.app/your-workspace/issue/KEN-0001|[KEN-0001]>* cuts the check time; I read it after it merges._

```
Completed
```

- *<https://linear.app/your-workspace/issue/VGS-0004|[VGS-0004]>* Test windows leave your idle timer alone _(the change has been integrated)_.

```
In progress
```

- *<https://linear.app/your-workspace/issue/VGS-0007|[VGS-0007]>* Power settings pane with the idle timeline
- *<https://linear.app/your-workspace/issue/KEN-0008|[KEN-0008]>* Overseer restarts when its plan ends
- Moving four overseers to the account with the most room

```
Blocked
```

- *<https://linear.app/your-workspace/issue/FLT-0009|[FLT-0009]>* Work resumes automatically once overseers can restart after their plans end.

```
Waiting on you
```

- *<https://linear.app/your-workspace/issue/VG-0010|[VG-0010]>* Certified-mail receipt number for the Forms 8606

_Due by mail on Oct 23._

```
Headroom remaining
```

- *Claude:* 52% _(3 accounts)_
- *Codex:* 58% _(3 accounts)_
- *Copilot:* 9% _(1 account)_

_ai10 reaches its limit before Saturday; its overseers move first._

```
Jarvis self-analysis
```

- *Good:* Found the overseer outage cause within 30 minutes
- *Bad:* Missed two stopped overseers for 11 hours

_*<https://linear.app/your-workspace/issue/KEN-0008|[KEN-0008]>* restarts a stopped overseer on its own._

`Next report: 1 pm`
````

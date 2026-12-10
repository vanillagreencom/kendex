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
- A report names the author's significant misses since the previous report.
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

A consumer's user instruction that sets a report format for its reader overrides the shared format for that reader.

Put the whole Jarvis or overseer report in one standard Markdown file. Send the attachment with one plain sentence that identifies the report.

### Summary shape

- Open with separate Overall, What's going well and What's not going well quote blocks. Give Overall in one or two sentences.
- Describe significant outcomes and delays in plain words. Name what each selected item does for the reader, where it stands and what causes any delay. Say what has finished or what event the work waits on next. Leave out review rounds, round limits, review corrections, approved file lists and build rounds. Replace a status alone, such as “In review,” with the next event. Read the full Story and Why this matters. Check the acceptance criteria if the intended change is unclear.
  - “Icons look sharp at every screen scale: finished, and it merges after the Settings change it shares files with.”
  - For an ID that stands in for what it names, follow [References and markup](messages.md#references-and-markup).
- Link each selected item to its owning issue and use its ID as the link label. Include the reason for each newly opened item in its summary line.
- Cite GitHub as the source of each claimed pull request merge, using a separate link to the merged pull request. Describe work as complete after its acceptance checks pass. Pending live checks belong in the status of the work.
- Name each worker past 3.5 hours, why the work is taking that long and what is being done. For other blockers, give the cause and next action.
- Give the next report time when scheduled, using the reader's [time zone](messages.md#times).

### Waiting on you

- Read current open owner requests and replies since the last report. Explain a failed read if it affects a decision.
- Include only decisions or actions the reader owes. Name each decision or action, link to its thread and state when a deadline applies and what it does.
- Show a reserved request as answered once its resolution stands. Keep that status in the open requests until it closes.

### Figures

- Use the Numbers section for the report's figures. Name their source and window. Read each figure from its source. Give a plain cause when a read fails.
- Give one Headroom remaining line per provider, with its remaining percent and account count. Put any capacity risk and action in the written summary.

### Summary template

Use the Markdown below for the attachment. Include sections with material to report and replace the sample values with current evidence.

```markdown
> **Overall:** [Outcome and current risk.]

> **What's going well:** [Progress and its effect.]

> **What's not going well:** [Delay or problem, its cause and what is being done.]

[Significant outcomes and delays. Name each worker past 3.5 hours with the reason and action.]

## Waiting on you

- [Decision or action the reader owes, linked to its source.]

**Next report** [Time in the reader's time zone.]

## Numbers

[Source and reporting window.]

- [Figure and value, or the cause of a failed read.]

## Headroom remaining

- [Provider and remaining percent, with its account count.]
```
